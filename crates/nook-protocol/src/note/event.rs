//! What is recorded about the note of an agent.

use serde::{Deserialize, Serialize};

/// The data of [`Event::NoteLeft`](crate::event::Event::NoteLeft): what the agent wants somebody to
/// know. The agent wrote it, so it can be wrong.
///
/// The agent left the note for the user in its last message. Recorded once for a run, after
/// the agent has ended, and once more after the same run let it solve a conflict. The last one of a
/// run counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNote {
    /// The text, which is never blank and has no control characters other than line
    /// breaks.
    pub text: String,
    /// Whether the note was too long and only its beginning is here.
    pub is_cut: bool,
    /// Whether the note had its beginning and its end. Without one of them, `text` can
    /// have more of the last message than what was meant as the note.
    pub is_complete: bool,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::AgentNote;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_note() -> AgentNote {
        AgentNote {
            text: "the docs\nare wrong".to_owned(),
            is_cut: false,
            is_complete: true,
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![sample_recorded(15, Event::NoteLeft(sample_note()))]
    }
}
