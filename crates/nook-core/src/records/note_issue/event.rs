//! Recording an issue from a note in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::note_issue::event::*;

impl EventStore {
    /// Records the issue that the user opened from a note.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_issue(&mut self, id: TaskId, opened: IssueOpened) -> Result<(), Error> {
        self.record(id, Event::IssueOpened(opened))
    }
}
