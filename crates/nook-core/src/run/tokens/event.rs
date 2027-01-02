use nook_agent::Tokens;
use nook_protocol::event::{Event, TokensUsed};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

impl EventStore {
    pub(crate) fn record_tokens(&mut self, id: TaskId, tokens: Tokens) -> Result<(), Error> {
        self.record(id, Event::TokensUsed(TokensUsed { tokens }))
    }
}
