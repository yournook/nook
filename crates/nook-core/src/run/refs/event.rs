//! Recording changed refs in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::refs::event::*;

impl EventStore {
    /// Records that refs other than the task branch, or shared Git settings,
    /// changed while the agent or the checks of a task ran.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_refs_changed(
        &mut self,
        id: TaskId,
        changed: RefsChanged,
    ) -> Result<(), Error> {
        self.record(id, Event::RefsChanged(changed))
    }
}
