//! Recording changed refs in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::refs::event::*;

impl EventStore {
    pub(crate) fn record_refs_changed(
        &mut self,
        id: TaskId,
        changed: RefsChanged,
    ) -> Result<(), Error> {
        self.record(id, Event::RefsChanged(changed))
    }
}
