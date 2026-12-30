//! Recording what an agent tells Nook through its hook in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::operation::event::*;

impl EventStore {
    /// Records that an operation of the agent of a task was refused.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_operation_refused(
        &mut self,
        id: TaskId,
        refused: OperationRefused,
    ) -> Result<(), Error> {
        self.record(id, Event::OperationRefused(refused))
    }

    /// Records which conversation the agent of a task has.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_session(&mut self, id: TaskId, reported: SessionReported) -> Result<(), Error> {
        self.record(id, Event::SessionReported(reported))
    }

    /// Records that the agent of a task ended without having told Nook anything.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_agent_unheard(&mut self, id: TaskId, unheard: AgentUnheard) -> Result<(), Error> {
        self.record(id, Event::AgentUnheard(unheard))
    }
}
