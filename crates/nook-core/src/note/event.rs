//! What is recorded about the note of an agent.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::NoteLeft`]: what the agent wants somebody to know. The agent
/// wrote it, so it can be wrong.
///
/// The agent left the note for the user in its last message. Recorded once for a run, after
/// the agent has ended. One from a message after which Nook sent the agent back is recorded with
/// that, in [`AgentSentBack`](crate::event::AgentSentBack). The last note of a run counts.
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
    /// Whether the agent left the note before Nook [sent it back](crate::during), and not in the
    /// last message of the run.
    #[serde(default)]
    pub before_sent_back: bool,
}

impl EventStore {
    /// Records the note that the agent of a task left.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_note(&mut self, id: TaskId, note: AgentNote) -> Result<(), Error> {
        self.record(id, Event::NoteLeft(note))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::AgentNote;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_note() -> AgentNote {
        AgentNote {
            text: "the docs\nare wrong".to_owned(),
            is_cut: false,
            is_complete: true,
            before_sent_back: false,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(15, Event::NoteLeft(sample_note()))]
    }
}

#[cfg(test)]
mod tests;
