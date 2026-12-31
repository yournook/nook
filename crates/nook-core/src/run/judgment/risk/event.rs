//! Recording the risk of a task in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::judgment::risk::event::*;

impl EventStore {
    pub fn record_risk(&mut self, id: TaskId, risk: Risk) -> Result<(), Error> {
        self.record(id, Event::RiskJudged(risk))
    }
}
