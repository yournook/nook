//! Recording the processes of a task in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::store::EventStore;
use crate::task::TaskId;

pub use nook_protocol::recovery::event::*;

impl EventStore {
    /// Records that a process group was started for a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_process_group(
        &mut self,
        id: TaskId,
        started: ProcessGroupStarted,
    ) -> Result<(), Error> {
        self.record(id, Event::ProcessGroupStarted(started))
    }
}
