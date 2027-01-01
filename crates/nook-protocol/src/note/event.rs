use serde::{Deserialize, Serialize};

/// The data of [`Event::NoteLeft`](crate::event::Event::NoteLeft). The agent wrote it, so it can be
/// wrong.
///
/// Recorded once for a run, after the agent has ended, and once more after the same run let it
/// solve a conflict. The last one of a run counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNote {
    /// This is never blank and has no control characters other than line breaks.
    pub text: String,
    /// Only its beginning is here then.
    pub is_cut: bool,
    /// Without its beginning or its end, `text` can have more of the last message than what was
    /// meant as the note.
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
