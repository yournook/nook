//! The long texts of a task, which a client gets from the daemon piece by piece.

use serde::{Deserialize, Serialize};

use crate::protocol::base64_text;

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
        /// `SETTLED`.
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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{Stream, TaskText, TextPiece};
    use crate::commits::TaskCommit;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;

    #[must_use]
    pub fn all() -> Samples {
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
