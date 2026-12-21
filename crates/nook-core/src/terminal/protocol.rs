//! What a client and the daemon send each other about the session of an interactive
//! agent. [`Response::SessionResized`] says that the terminal of a session got this size,
//! after the output before it. [`Response::SessionEnded`] says that the session has ended. It
//! is the last message of a connection that is attached.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::error::describe;
use crate::project::ProjectName;
use crate::protocol::{ErrorCode, Reply, Response, base64_text};
#[cfg(doc)]
use crate::protocol::{MAX_LINE_BYTES, Request};
use crate::scheduler::Scheduler;
use crate::task::TaskId;
use crate::terminal::TerminalSize;

/// Shows the terminal of an interactive agent and takes over the connection.
/// It answers with the messages described in the documentation of
/// [`crate::protocol`], or with an error if it is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attach {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The size that the terminal gets.
    #[serde(flatten)]
    pub size: TerminalSize,
}

impl Attach {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Reply {
        match scheduler.attach(self.project, self.task, self.size).await {
            Ok(attachment) => Reply::Session(attachment),
            Err(error) => Reply::One(Response::error(ErrorCode::RequestFailed, describe(&error))),
        }
    }
}

/// Ends the session of an interactive agent that runs. What the agent left is
/// committed and checked, as after an agent that exited with code 0. It answers
/// [`Response::FinishRequested`] without waiting for that, so the agent may still be
/// stopping then, and is refused if no session runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishSession {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl FinishSession {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .finish_session(self.project, self.task)
            .await
            .map(|()| Response::FinishRequested)
    }
}

/// A message from a client that [`Request::Attach`] attached to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionInput {
    /// Types on the terminal.
    Input {
        /// What is typed. A message has to fit into [`MAX_LINE_BYTES`].
        #[serde(with = "base64_text")]
        bytes: Vec<u8>,
    },
    /// Gives the terminal another size.
    Resize(TerminalSize),
}

/// The agent printed something on the terminal of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOutput {
    /// What it printed. A character or an escape sequence can go on in the next
    /// message.
    #[serde(with = "base64_text")]
    pub bytes: Vec<u8>,
}

#[cfg(test)]
pub(crate) mod samples {
    use std::num::NonZeroU16;

    use super::{Attach, FinishSession, SessionInput, SessionOutput};
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;
    use crate::terminal::TerminalSize;

    fn sample_size() -> TerminalSize {
        TerminalSize {
            rows: NonZeroU16::new(24).unwrap(),
            cols: NonZeroU16::new(80).unwrap(),
        }
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::Attach(Attach {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    size: sample_size(),
                }),
                Request::FinishSession(FinishSession {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
            ],
            inputs: vec![
                SessionInput::Input {
                    bytes: b"\xff\x00\r".to_vec(),
                },
                SessionInput::Resize(sample_size()),
            ],
            responses: vec![
                Response::FinishRequested,
                Response::SessionResized(sample_size()),
                Response::SessionOutput(SessionOutput {
                    bytes: b"\xff\x00\x1b[m".to_vec(),
                }),
                Response::SessionEnded,
            ],
        }
    }
}
