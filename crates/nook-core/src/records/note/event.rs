//! Recording the note of an agent in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::note::event::*;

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
mod tests;
