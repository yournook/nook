use nook_agent::Tokens;
use nook_protocol::event::{Event, TokensUsed};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};

impl EventStore {
    pub(crate) fn record_tokens(&mut self, id: TaskId, tokens: Tokens) -> Result<(), Error> {
        self.record(id, Event::TokensUsed(TokensUsed { tokens }))
    }

    /// Does nothing if `may` says no.
    pub(super) fn record_tokens_if(
        &mut self,
        id: TaskId,
        tokens: Tokens,
        may: impl FnOnce(&Task) -> bool,
    ) -> Result<(), Error> {
        let used = Event::TokensUsed(TokensUsed { tokens });
        self.record_if(id, vec![used], may)
    }
}
