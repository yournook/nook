//! Recording the start of an agent in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::agent::event::*;

impl EventStore {
    pub fn record_agent_started(&mut self, id: TaskId, started: AgentStarted) -> Result<(), Error> {
        self.record(id, Event::AgentStarted(started))
    }
}

impl EventStore {
    pub(crate) fn record_conversation_left(
        &mut self,
        id: TaskId,
        reason: String,
    ) -> Result<(), Error> {
        self.record(id, Event::ConversationLeft(ConversationLeft { reason }))
    }

    pub fn record_agent_prompt(
        &mut self,
        id: TaskId,
        prompted: AgentPrompted,
    ) -> Result<(), Error> {
        self.record(id, Event::AgentPrompted(prompted))
    }

    pub fn record_agent_extended(
        &mut self,
        id: TaskId,
        extended: AgentExtended,
    ) -> Result<(), Error> {
        self.record(id, Event::AgentExtended(extended))
    }
}
