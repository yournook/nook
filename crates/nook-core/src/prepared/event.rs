//! Recording a prepared worktree in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::store::EventStore;
use crate::task::TaskId;

pub use nook_protocol::prepared::event::*;

impl EventStore {
    /// Records what nook put in the worktree of a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_prepared(
        &mut self,
        id: TaskId,
        prepared: WorktreePrepared,
    ) -> Result<(), Error> {
        self.record(id, Event::WorktreePrepared(prepared))
    }
}
