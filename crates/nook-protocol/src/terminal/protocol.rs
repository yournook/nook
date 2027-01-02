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
    /// text. What is typed after it waits for it.
    Submit {
        #[serde(with = "base64_text")]
        bytes: Vec<u8>,
    },
    Resize(TerminalSize),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionOutput {
    /// A character or an escape sequence can go on in the next message.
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
                Response::SessionResized(sample_size()),
                Response::SessionOutput(SessionOutput {
                    bytes: b"\xff\x00\x1b[m".to_vec(),
                }),
                Response::SessionCaughtUp,
                Response::SessionEnded,
            ],
        }
    }
}
