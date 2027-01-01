use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::config::event::*;

impl EventStore {
    pub(crate) fn record_config(
        &mut self,
        id: TaskId,
        config: ConfigRecorded,
    ) -> Result<(), Error> {
        self.record(id, Event::ConfigRecorded(config))
    }
}
