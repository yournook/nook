//! The file with the operations of one run of an agent, next to the logs of the run.
//!
//! Each line is JSON. An operation has its line before the agent gets the answer, so none is
//! missing after a crash of the daemon. How it ended comes later, if the agent says so, in
//! another line with the same `call`. `docs/status-json/agent-runs.md` describes the lines.
//!
//! Each operation has its number, so [`count`] reads only the end of the file.
//!
//! The file has the limit of a log. Unlike the output of a process, it is written by the
//! daemon alone, so it never gets larger than that.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead as _, BufReader, Read, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nook_agent::{Answer, Operation, OperationEnd};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::unix_millis;
use crate::private;
use crate::task_log::LIMIT;

/// What the last line says if operations were left out.
const CUT: &str = "operations over the limit of 64 MiB were left out";

/// How many bytes of the end [`count`] looks at first. An operation is rarely as long.
const TAIL: u64 = 65_536;

/// How many bytes of the end [`count`] looks at next, before it reads the whole file.
const LONG_TAIL: u64 = 1_048_576;

/// A line of the file.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Line {
    Operation(LoggedOperation),
    /// How the operation with this `call` ended.
    Ended {
        run: u32,
        #[serde(rename = "at_ms", with = "unix_millis")]
        at: SystemTime,
        call: String,
        end: OperationEnd,
    },
    /// There were more operations than fit. Nothing follows.
    Cut {
        message: String,
    },
}

impl Line {
    /// Reads a line, or `None` if it is not whole, which a full disk can leave.
    #[must_use]
    pub fn read(line: &[u8]) -> Option<Self> {
        serde_json::from_slice(line).ok()
    }
}

/// An operation that the agent asked about, and what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggedOperation {
    /// The run of the task, counted from 1.
    pub run: u32,
    /// Its place among the operations of the run, counted from 1.
    pub number: usize,
    /// When the agent asked.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// The ID that the agent gives the operation.
    pub call: Option<String>,
    /// What Nook [keeps](Operation::to_keep) of it.
    pub operation: Operation,
    #[serde(flatten)]
    pub answer: Answer,
    /// How it ended, if the agent said so. It is in a line of its own.
    #[serde(skip)]
    pub end: Option<OperationEnd>,
}

/// What a file has in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LoggedOperations {
    /// In the order in which the agent asked.
    pub operations: Vec<LoggedOperation>,
    /// Whether there were more than fit.
    pub is_cut: bool,
}

/// The file with the operations in `logs`, the directory of one run.
pub(crate) fn path(logs: &Path) -> PathBuf {
    logs.join("agent.operations")
}

/// The open file of a run.
#[derive(Debug)]
pub(crate) struct OperationLog {
    file: File,
    limit: u64,
    is_cut: bool,
    /// The number of the last operation.
    last: usize,
}

impl OperationLog {
    /// Creates the empty file in `logs`, which is created if needed. Only their owner can
    /// access them.
    pub(crate) fn create(logs: &Path) -> Result<Self, Error> {
        let path = path(logs);
        let open = || {
            private::create_dir(logs)?;
            let file = private::file().append(true).open(&path)?;
            file.set_len(0)?;
            Ok(file)
        };
        let file = open().map_err(|source: io::Error| {
            let what = format!("could not open the list of operations {}", path.display());
            Error::failed(what, source)
        })?;
        Ok(Self {
            file,
            limit: LIMIT,
            is_cut: false,
            last: 0,
        })
    }

    /// The number for the next operation.
    pub(crate) fn next_number(&mut self) -> usize {
        self.last += 1;
        self.last
    }

    /// Adds `line`, or the line that says that something was left out if there is no room for
    /// both. Nothing follows that one.
    pub(crate) fn add(&mut self, line: &Line) -> io::Result<()> {
        if self.is_cut {
            return Ok(());
        }
        let cut = text(&Line::Cut {
            message: CUT.to_owned(),
        })?;
        let line = text(line)?;
        let after = self.file.metadata()?.len() + (line.len() + cut.len()) as u64;
        self.is_cut = after > self.limit;
        self.file
            .write_all(if self.is_cut { &cut } else { &line }.as_bytes())
    }
}

fn text(line: &Line) -> io::Result<String> {
    Ok(serde_json::to_string(line)? + "\n")
}

/// How many operations are in the file `path`, and whether there were more than fit. It reads
/// from the end only as much as it needs, so a long list takes no longer than a short one.
///
/// # Errors
///
/// Fails if the file cannot be read.
pub(crate) fn count(path: &Path) -> io::Result<(usize, bool)> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut is_cut = false;
    for size in [TAIL, LONG_TAIL, len] {
        let from = len.saturating_sub(size);
        file.seek(SeekFrom::Start(from))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        // The first line can have begun before `from`, and is then no whole one.
        for line in tail.rsplit(|&byte| byte == b'\n') {
            match Line::read(line) {
                Some(Line::Operation(last)) => return Ok((last.number, is_cut)),
                Some(Line::Cut { .. }) => is_cut = true,
                Some(Line::Ended { .. }) | None => {}
            }
        }
    }
    Ok((0, is_cut))
}

/// Reads the operations in `file`. A line that is not whole is left out.
///
/// # Errors
///
/// Fails if `file` cannot be read.
pub fn read(file: impl Read) -> io::Result<LoggedOperations> {
    let mut logged = LoggedOperations::default();
    let mut calls = HashMap::new();
    for line in BufReader::new(file).split(b'\n') {
        match Line::read(&line?) {
            Some(Line::Operation(operation)) => {
                if let Some(call) = &operation.call {
                    calls.insert(call.clone(), logged.operations.len());
                }
                logged.operations.push(operation);
            }
            Some(Line::Ended { call, end, .. }) => {
                if let Some(&index) = calls.get(&call) {
                    logged.operations[index].end = Some(end);
                }
            }
            Some(Line::Cut { .. }) => logged.is_cut = true,
            None => {}
        }
    }
    Ok(logged)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::TempHome;

    use super::{Line, LoggedOperation, LoggedOperations, OperationLog, TAIL, count, path};
    use crate::operation::{Answer, Operation, OperationEnd};

    fn read(path: &Path) -> io::Result<LoggedOperations> {
        super::read(File::open(path)?)
    }

    fn operation(call: &str) -> LoggedOperation {
        LoggedOperation {
            run: 2,
            number: 1,
            at: UNIX_EPOCH + Duration::from_millis(7),
            call: Some(call.to_owned()),
            operation: Operation::Command {
                command: "ls".to_owned(),
            },
            answer: Answer::Allow,
            end: None,
        }
    }

    fn ended(call: &str) -> Line {
        Line::Ended {
            run: 2,
            at: UNIX_EPOCH + Duration::from_millis(9),
            call: call.to_owned(),
            end: OperationEnd::Failed,
        }
    }

    #[test]
    fn the_count_is_the_number_of_the_last_operation_wherever_that_is() {
        let home = TempHome::new();
        let logs = home.path().join("logs");
        let counted = || count(&path(&logs)).unwrap();
        let mut log = OperationLog::create(&logs).unwrap();
        assert_eq!(counted(), (0, false));
        log.add(&ended("unknown")).unwrap();
        assert_eq!(counted(), (0, false));

        for expected in 1..=3 {
            let numbered = LoggedOperation {
                number: log.next_number(),
                ..operation("a")
            };
            log.add(&Line::Operation(numbered)).unwrap();
            assert_eq!(counted(), (expected, false));
        }
        // The last operation is far from the end.
        for _ in 0..TAIL / 32 {
            log.add(&ended("a")).unwrap();
        }
        assert_eq!(counted(), (3, false));
        log.limit = 0;
        log.add(&ended("a")).unwrap();
        assert_eq!(counted(), (3, true));

        // One operation is longer than what is looked at first.
        let mut log = OperationLog::create(&logs).unwrap();
        let edit_of_many = LoggedOperation {
            number: 4,
            operation: Operation::Edit {
                paths: vec!["p".repeat(4096); 40],
            },
            ..operation("b")
        };
        log.add(&Line::Operation(edit_of_many)).unwrap();
        assert_eq!(counted(), (4, false));
    }

    #[test]
    fn a_file_never_gets_larger_than_its_limit_and_its_end_says_what_is_missing() {
        let home = TempHome::new();
        let logs = home.path().join("logs");
        let file = path(&logs);
        let size = || fs::metadata(&file).unwrap().len();
        let mut log = OperationLog::create(&logs).unwrap();
        log.add(&Line::Operation(operation("a"))).unwrap();
        log.limit = 2 * size();
        // There is room for another one, but then not for the line about what is missing.
        log.add(&Line::Operation(operation("b"))).unwrap();
        log.add(&ended("a")).unwrap();

        assert!(size() <= log.limit);
        let logged = read(&file).unwrap();
        assert_eq!(logged.operations, [operation("a")]);
        assert!(logged.is_cut);
        let text = fs::read_to_string(&file).unwrap();
        let end = r#"{"type":"cut","message":"operations over the limit of 64 MiB were left out"}"#;
        assert_eq!(text.lines().last(), Some(end));
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_file_is_full_only_once_the_last_line_would_not_fit() {
        let home = TempHome::new();
        let logs = home.path().join("logs");
        let size = || fs::metadata(path(&logs)).unwrap().len();
        let mut log = OperationLog::create(&logs).unwrap();
        log.add(&Line::Operation(operation("a"))).unwrap();
        let line = size();
        log.limit = 0;
        log.add(&Line::Operation(operation("b"))).unwrap();
        let cut = size() - line;

        for (limit, fits) in [(line + cut, true), (line + cut - 1, false)] {
            let mut log = OperationLog::create(&logs).unwrap();
            log.limit = limit;
            log.add(&Line::Operation(operation("a"))).unwrap();
            let logged = read(&path(&logs)).unwrap();
            assert_eq!(
                (logged.operations.len(), logged.is_cut),
                (usize::from(fits), !fits)
            );
        }
    }

    #[test]
    fn an_end_belongs_to_the_operation_with_its_call_and_a_broken_line_to_none() {
        let home = TempHome::new();
        let logs = home.path().join("logs");
        let mut log = OperationLog::create(&logs).unwrap();
        for line in [
            Line::Operation(operation("a")),
            Line::Operation(operation("b")),
            ended("a"),
            ended("unknown"),
        ] {
            log.add(&line).unwrap();
        }
        let mut text = fs::read_to_string(path(&logs)).unwrap();
        text.push_str("{\"type\":\"operation\",\"ru");
        fs::write(path(&logs), text).unwrap();

        let logged = read(&path(&logs)).unwrap();

        let failed = LoggedOperation {
            end: Some(OperationEnd::Failed),
            ..operation("a")
        };
        assert_eq!(logged.operations, [failed, operation("b")]);
        assert!(!logged.is_cut);
    }
}
