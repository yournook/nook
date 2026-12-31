//! Recording the checks in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::check::event::*;

impl EventStore {
    pub fn record_checks_planned(
        &mut self,
        id: TaskId,
        planned: ChecksPlanned,
    ) -> Result<(), Error> {
        self.record(id, Event::ChecksPlanned(planned))
    }

    pub fn record_check_started(&mut self, id: TaskId, started: CheckStarted) -> Result<(), Error> {
        self.record(id, Event::CheckStarted(started))
    }

    pub fn record_check_waiting(&mut self, id: TaskId, waiting: CheckWaiting) -> Result<(), Error> {
        self.record(id, Event::CheckWaiting(waiting))
    }

    pub fn record_check(&mut self, id: TaskId, result: CheckResult) -> Result<(), Error> {
        self.record(id, Event::CheckResult(result))
    }
}
