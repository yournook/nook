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

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::error::describe;
use crate::git::Printed;
use crate::protocol::{ErrorCode, Response, base64_text};

/// How many bytes a piece has, except for the last one.
const PIECE: usize = 256 * 1024;

/// Which text of a task a client wants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "text", rename_all = "snake_case")]
pub enum TaskText {
    /// What a step printed.
    Log {
        /// The ID of the step, as in [`StepLog`](crate::status::StepLog).
        step: String,
        stream: Stream,
        /// How many bytes the client has already.
        from: u64,
        /// Whether to leave out what can still be cut off because the step goes on, see
        /// [`SETTLED`](crate::task_log::SETTLED).
        only_settled: bool,
    },
    /// The lines about the operations of the agent of a run, which
    /// [`operation::log`](crate::operation::log) reads.
    Operations {
        run: u32,
        /// How many bytes the client has already.
        from: u64,
    },
    /// The patch of everything that the task changed, as it was checked.
    Diff,
    /// The patch of one file between the start of the task and its commit.
    File { path: String },
    /// What one of the commits of the task changed: a line `<added>\t<deleted>\t<path>` for
    /// each file, an empty line, and the patch.
    Commit { hash: String },
}

/// One of the two outputs of a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    Stderr,
}

/// A part of a [`TaskText`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextPiece {
    /// Whether the text begins again, because it is shorter than what the client has. Only the
    /// first piece says so.
    pub restarts: bool,
    #[serde(with = "base64_text")]
    pub bytes: Vec<u8>,
    /// Whether the text ends here.
    pub is_last: bool,
}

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
pub(crate) mod samples {
    use super::{Stream, TaskText, TextPiece};
    use crate::commits::TaskCommit;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;

    pub(crate) fn all() -> Samples {
        let project = || "app".parse().unwrap();
        let task = TaskId::new(7).unwrap();
        let texts = [
            TaskText::Log {
                step: "run-2/check-1".to_owned(),
                stream: Stream::Stdout,
                from: 0,
                only_settled: false,
            },
            TaskText::Log {
                step: "agent".to_owned(),
                stream: Stream::Stderr,
                from: 512,
                only_settled: true,
            },
            TaskText::Operations { run: 2, from: 0 },
            TaskText::Diff,
            TaskText::File {
                path: "src/a b.rs".to_owned(),
            },
            TaskText::Commit {
                hash: "c0ffee".to_owned(),
            },
        ];
        let read = |text| Request::ReadText {
            project: project(),
            task,
            text,
        };
        let mut requests: Vec<_> = texts.map(read).into();
        requests.extend([
            Request::CountOperations {
                project: project(),
                task,
                run: 2,
            },
            Request::ListCommits {
                project: project(),
                task,
            },
        ]);
        Samples {
            requests,
            responses: vec![
                Response::TaskText(TextPiece {
                    restarts: true,
                    // Not UTF-8.
                    bytes: b"one\n\xff".to_vec(),
                    is_last: false,
                }),
                Response::TaskText(TextPiece {
                    restarts: false,
                    bytes: Vec::new(),
                    is_last: true,
                }),
                Response::OperationsCounted {
                    total: 12,
                    is_cut: true,
                },
                Response::Commits {
                    commits: vec![TaskCommit {
                        hash: "c0ffee".to_owned(),
                        message: "Add a file\n\nIt was missing.".to_owned(),
                    }],
                },
            ],
            ..Samples::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nook_test_support::TempHome;

    use super::{PIECE, Text};
    use crate::protocol::Response;

    /// The pieces that are left of `text`: whether it restarts, and how long it is.
    fn pieces(mut text: Text) -> Vec<(bool, usize)> {
        let mut pieces = Vec::new();
        loop {
            let (Response::TaskText(piece), is_last) = text.next() else {
                panic!("the text could not be read");
            };
            assert_eq!(piece.is_last, is_last);
            pieces.push((piece.restarts, piece.bytes.len()));
            if is_last {
                return pieces;
            }
        }
    }

    #[test]
    fn a_long_text_comes_in_pieces_and_the_last_one_is_shorter() {
        let home = TempHome::new();
        let path = home.path().join("log");
        fs::write(&path, vec![b'x'; 2 * PIECE + 10]).unwrap();
        let of = |from, limit| pieces(Text::of_file(&path, from, limit).unwrap());
        let whole = PIECE as u64;

        assert_eq!(
            of(0, u64::MAX),
            [(false, PIECE), (false, PIECE), (false, 10)]
        );
        assert_eq!(of(whole + 10, u64::MAX), [(false, PIECE), (false, 0)]);
        assert_eq!(of(2 * whole, 2 * whole + 3), [(false, 3)]);
        assert_eq!(of(2 * whole, whole), [(false, 0)], "it is over the limit");
        assert_eq!(of(2 * whole + 10, u64::MAX), [(false, 0)]);
        // The client has more than there is.
        assert_eq!(of(2 * whole + 11, whole + 1), [(true, PIECE), (false, 1)]);
    }

    #[test]
    fn a_text_that_is_not_there_is_an_error_with_its_path() {
        let home = TempHome::new();
        let path = home.path().join("log");

        let error = Text::of_file(&path, 0, u64::MAX).unwrap_err().to_string();

        assert_eq!(error, format!("could not read {}", path.display()));
    }
}
