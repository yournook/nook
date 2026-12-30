//! The long texts of a task, which a client gets from the daemon piece by piece: its logs, the
//! operations of its agent, its diff, and the patches of its files and commits.
//!
//! A client may be on another machine, so it never reads a file of the daemon. It cannot name
//! one either: a [`TaskText`] says what the text is, and the daemon finds the file, which is
//! always one of the task.
//!
//! The daemon has only one [`TextPiece`] of a text in memory, and reads the next one when the
//! client has taken that. So a long text and a slow client cost no more than others.

use std::fs::File;
use std::io::{self, Read, Seek as _, SeekFrom, Take};
use std::path::Path;

use crate::Error;
use crate::repository::git::Printed;
use crate::service::protocol::{ErrorCode, Response};
use crate::system::error::describe;

pub use nook_protocol::task_text::*;

/// How many bytes a piece has, except for the last one.
const PIECE: usize = 256 * 1024;

/// A text that is sent to a client.
#[derive(Debug)]
pub struct Text {
    source: Source,
    /// What it is, for an error.
    name: String,
    restarts: bool,
}

#[derive(Debug)]
enum Source {
    File(Take<File>),
    Patch(Box<Printed>),
}

impl Text {
    /// What comes after the first `from` bytes of the file `path`, but nothing that is behind
    /// its first `limit` bytes. All of that if the file is shorter than `from`, because it was
    /// replaced then.
    pub(crate) fn of_file(path: &Path, from: u64, limit: u64) -> Result<Self, Error> {
        let name = path.display().to_string();
        let open = || {
            let mut file = File::open(path)?;
            let restarts = file.metadata()?.len() < from;
            let from = if restarts { 0 } else { from };
            file.seek(SeekFrom::Start(from))?;
            Ok((file.take(limit.saturating_sub(from)), restarts))
        };
        match open() {
            Ok((file, restarts)) => Ok(Self {
                source: Source::File(file),
                name,
                restarts,
            }),
            Err(source) => Err(could_not_read(&name, source)),
        }
    }

    pub(crate) fn of_patch(patch: Printed) -> Self {
        Self {
            source: Source::Patch(Box::new(patch)),
            name: "the patch".to_owned(),
            restarts: false,
        }
    }

    /// The message with the next piece, or with why there is none, and whether it is the last
    /// one. It blocks.
    pub(crate) fn next(&mut self) -> (Response, bool) {
        let mut bytes = Vec::new();
        let read = match &mut self.source {
            Source::File(file) => file.take(PIECE as u64).read_to_end(&mut bytes),
            Source::Patch(patch) => patch.take(PIECE as u64).read_to_end(&mut bytes),
        };
        match read {
            Ok(read) => {
                let is_last = read < PIECE;
                let piece = TextPiece {
                    restarts: std::mem::take(&mut self.restarts),
                    bytes,
                    is_last,
                };
                (Response::TaskText(piece), is_last)
            }
            Err(source) => {
                let error = could_not_read(&self.name, source);
                let failed = Response::error(ErrorCode::RequestFailed, describe(&error));
                (failed, true)
            }
        }
    }
}

fn could_not_read(what: &str, source: io::Error) -> Error {
    Error::failed(format!("could not read {what}"), source)
}

#[cfg(test)]
mod tests;
