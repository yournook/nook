//! [`Response::SessionResized`](crate::protocol::Response::SessionResized) comes after the output
//! that belongs to the old size.

use serde::{Deserialize, Serialize};

use crate::protocol::base64_text;

#[cfg(doc)]
use crate::protocol::{MAX_LINE_BYTES, Request};
use crate::terminal::TerminalSize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionInput {
    Input {
        /// A message has to fit into [`MAX_LINE_BYTES`].
        #[serde(with = "base64_text")]
        bytes: Vec<u8>,
    },
    /// A pasted text, and then an enter. Many programs take an enter that comes together with a
    /// text for a part of it, so the daemon gives it only some time after the program has read the
    /// text. What is typed after it waits for it. Ctrl+c or esc alone do not: nook then gives up
    /// the enter, as it does for a program that does not read the text within seconds.
    Submit {
        #[serde(with = "base64_text")]
        bytes: Vec<u8>,
    },
    Resize(TerminalSize),
}

/// How far a client is in the output of a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPlace {
    /// Each program that is started has another one. Empty for a client that was not there yet.
    pub recording: String,
    /// The bytes of all lines with a
    /// [`Response::SessionResized`](crate::protocol::Response::SessionResized) or a
    /// [`SessionOutput`], with their ends, from the start of the recording.
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOutput {
    /// A character or an escape sequence can go on in the next message.
    #[serde(with = "base64_text")]
    pub bytes: Vec<u8>,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{SessionInput, SessionOutput, SessionPlace};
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

    fn sample_place() -> SessionPlace {
        SessionPlace {
            recording: "0a1b2c3d4e5f6071".to_owned(),
            at: 4096,
        }
    }

    pub fn all() -> Samples {
        Samples {
            requests: vec![
                Request::Attach {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    size: sample_size(),
                    place: None,
                },
                Request::Attach {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    size: sample_size(),
                    place: Some(sample_place()),
                },
                Request::FinishSession {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: None,
                },
            ],
            inputs: vec![
                SessionInput::Input {
                    bytes: b"\xff\x00\r".to_vec(),
                },
                SessionInput::Submit {
                    bytes: b"\x1b[200~yes\x1b[201~".to_vec(),
                },
                SessionInput::Resize(sample_size()),
            ],
            responses: vec![
                Response::FinishRequested,
                Response::SessionFound {
                    place: sample_place(),
                    has_chat: true,
                },
                Response::SessionResized(sample_size()),
                Response::SessionOutput(SessionOutput {
                    bytes: b"\xff\x00\x1b[m".to_vec(),
                }),
                Response::SessionCaughtUp,
                Response::SessionSubmitted { is_entered: true },
                Response::SessionEnded,
            ],
        }
    }
}
