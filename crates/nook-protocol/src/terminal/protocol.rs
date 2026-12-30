//! What a client and the daemon send each other about the session of an interactive agent.
//! [`Response::SessionResized`](crate::protocol::Response::SessionResized) says that the terminal
//! of a session got this size, after the output before it.
//! [`Response::SessionEnded`](crate::protocol::Response::SessionEnded) says that the session has
//! ended. It is the last message of a connection that is attached.

use serde::{Deserialize, Serialize};

use crate::protocol::base64_text;

#[cfg(doc)]
use crate::protocol::{MAX_LINE_BYTES, Request};
use crate::terminal::TerminalSize;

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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{SessionInput, SessionOutput};
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;
    use crate::terminal::TerminalSize;
    use std::num::NonZeroU16;

    fn sample_size() -> TerminalSize {
        TerminalSize {
            rows: NonZeroU16::new(24).unwrap(),
            cols: NonZeroU16::new(80).unwrap(),
        }
    }

    pub fn all() -> Samples {
        Samples {
            requests: vec![
                Request::Attach {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    size: sample_size(),
                },
                Request::FinishSession {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                },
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
