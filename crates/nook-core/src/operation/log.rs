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
mod tests;
