//! Recording the account of an agent in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::account::event::*;

impl EventStore {
    pub(crate) fn record_account(
        &mut self,
        id: TaskId,
        account: Option<AccountUsed>,
    ) -> Result<(), Error> {
        self.record(id, Event::AccountTaken(AccountTaken { account }))
    }
}
