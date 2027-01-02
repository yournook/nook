use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::operation::event::*;

impl EventStore {
    pub fn record_operation_refused(
        &mut self,
        id: TaskId,
        refused: OperationRefused,
    ) -> Result<(), Error> {
        self.record(id, Event::OperationRefused(refused))
    }

    pub fn record_session(&mut self, id: TaskId, reported: SessionReported) -> Result<(), Error> {
        self.record(id, Event::SessionReported(reported))
    }

    pub(crate) fn record_end_announced(&mut self, id: TaskId) -> Result<(), Error> {
        self.record(id, Event::EndAnnounced(EndAnnounced {}))
    }

    pub(crate) fn record_done_said(&mut self, id: TaskId) -> Result<(), Error> {
        self.record(id, Event::DoneSaid(DoneSaid {}))
    }

    pub fn record_agent_unheard(&mut self, id: TaskId, unheard: AgentUnheard) -> Result<(), Error> {
        self.record(id, Event::AgentUnheard(unheard))
    }
}
