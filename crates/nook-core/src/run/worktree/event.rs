//! Recording the worktree of a task in the event store.

use nook_protocol::event::{Event, WorktreePrepared};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::worktree::event::*;

impl EventStore {
    pub fn record_worktree_created(
        &mut self,
        id: TaskId,
        created: WorktreeCreated,
    ) -> Result<(), Error> {
        self.record(id, Event::WorktreeCreated(created))
    }

    pub(crate) fn record_prepared(
        &mut self,
        id: TaskId,
        prepared: WorktreePrepared,
    ) -> Result<(), Error> {
        self.record(id, Event::WorktreePrepared(prepared))
    }
}
