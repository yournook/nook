//! Recording the configuration of a task in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::config::event::*;

impl EventStore {
    /// Records the configuration that a task runs with.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_config(
        &mut self,
        id: TaskId,
        config: ConfigRecorded,
    ) -> Result<(), Error> {
        self.record(id, Event::ConfigRecorded(config))
    }
}
