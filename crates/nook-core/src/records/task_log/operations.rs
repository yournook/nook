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

use std::fs::File;
use std::io::{self, Read, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use crate::Error;
use crate::records::task_log::LIMIT;
use crate::system::private;

pub use nook_protocol::operation::log::*;

/// What the last line says if operations were left out.
const CUT: &str = "operations over the limit of 64 MiB were left out";

/// How many bytes of the end [`count`] looks at first. An operation is rarely as long.
const TAIL: u64 = 65_536;

/// How many bytes of the end [`count`] looks at next, before it reads the whole file.
const LONG_TAIL: u64 = 1_048_576;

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

#[cfg(test)]
mod tests;
