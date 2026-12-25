//! What is recorded about the account of an agent.

use serde::{Deserialize, Serialize};

use super::{AccountId, AccountName};
use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// An account that an agent uses, as it was called then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountUsed {
    pub id: AccountId,
    pub name: AccountName,
}

/// The data of [`Event::AccountTaken`]. Recorded right before an agent starts, unless its run has
/// that account already. A run without this event uses the account
/// [`DEFAULT`](super::DEFAULT), as every run did before there were others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountTaken {
    /// `None` for [`DEFAULT`](super::DEFAULT), if the run had another one before because its
    /// conversation was gone.
    pub account: Option<AccountUsed>,
}

impl EventStore {
    /// Records that the agent of the task `id` is about to start with `account`.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_account(
        &mut self,
        id: TaskId,
        account: Option<AccountUsed>,
    ) -> Result<(), Error> {
        self.record(id, Event::AccountTaken(AccountTaken { account }))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{AccountTaken, AccountUsed};
    use crate::account::AccountId;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_account() -> AccountUsed {
        AccountUsed {
            id: AccountId::try_from("00c0ffee".to_owned()).unwrap(),
            name: "work".parse().unwrap(),
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        let taken = |account| Event::AccountTaken(AccountTaken { account });
        vec![
            sample_recorded(60, taken(Some(sample_account()))),
            sample_recorded(61, taken(None)),
        ]
    }
}
