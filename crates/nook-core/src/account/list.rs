//! What clients see of the accounts. Nothing in it is about a login.

use nook_agent::Kind;
use serde::{Deserialize, Serialize};

use super::file::File;
use super::{AccountKey, DEFAULT};
use crate::Error;

/// The accounts of every kind that can have several.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountList {
    /// Those of one kind are together, with [`DEFAULT`] first and then in the order in which
    /// they were added.
    pub accounts: Vec<AccountReport>,
    /// Why the choice does not count for some agents.
    pub overrides: Vec<Override>,
    /// Why Nook does not know the accounts now, for people. No new agent starts then.
    pub problem: Option<String>,
}

/// One account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReport {
    #[serde(flatten)]
    pub key: AccountKey,
    pub name: String,
    /// Whether new agents use it.
    pub is_chosen: bool,
    /// How many agents use it now.
    pub running: usize,
    /// Whether adding or removing it did not come to its end. It can only be removed then.
    pub is_left_over: bool,
}

/// A variable that a person has set and that says with which login agents work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Override {
    pub kind: Kind,
    pub variable: String,
    /// What people call the project whose `[env]` has it, or `None` for the login shell.
    pub project: Option<String>,
}

impl Override {
    /// Why the choice has no effect, in a sentence for people.
    #[must_use]
    pub fn describe(&self) -> String {
        let (variable, title) = (&self.variable, self.kind.title());
        let (scope, place) = match &self.project {
            Some(project) => (format!(" in {project}"), "its [env]"),
            None => (String::new(), "your login shell"),
        };
        format!(
            "The choice has no effect{scope}: {variable} in {place} decides about the login of \
             {title}."
        )
    }
}

impl AccountList {
    /// The accounts in `file`, of which no agent uses one. One that `is_changing` now is there
    /// only if it can be used.
    pub(super) fn of_file(
        file: &File,
        is_changing: impl Fn(AccountKey) -> bool,
    ) -> Result<Vec<AccountReport>, Error> {
        let mut accounts = Vec::new();
        for kind in Kind::all().filter(|kind| kind.login().is_some()) {
            let chosen = file.chosen(kind)?.map(|it| it.id);
            let named = file.of(kind).map(|it| {
                let is_left_over = it.unfinished.is_some();
                (Some(it.id), it.name.as_str(), is_left_over)
            });
            let named = named.filter(|&(id, _, is_left_over)| {
                !is_left_over || !is_changing(AccountKey { kind, id })
            });
            let all = [(None, DEFAULT, false)].into_iter().chain(named);
            accounts.extend(all.map(|(id, name, is_left_over)| AccountReport {
                key: AccountKey { kind, id },
                name: name.to_owned(),
                is_chosen: chosen == id,
                running: 0,
                is_left_over,
            }));
        }
        Ok(accounts)
    }

    /// The accounts of `kind`.
    pub fn of(&self, kind: Kind) -> impl Iterator<Item = &AccountReport> {
        let accounts = self.accounts.iter();
        accounts.filter(move |account| account.key.kind == kind)
    }

    /// The accounts of `kind` that agents can use.
    pub fn usable(&self, kind: Kind) -> impl Iterator<Item = &AccountReport> {
        self.of(kind).filter(|account| !account.is_left_over)
    }

    #[must_use]
    pub fn find(&self, key: AccountKey) -> Option<&AccountReport> {
        self.accounts.iter().find(|account| account.key == key)
    }

    /// The account that new agents of `kind` use.
    #[must_use]
    pub fn chosen(&self, kind: Kind) -> AccountKey {
        let chosen = self.of(kind).find(|account| account.is_chosen);
        chosen.map_or_else(|| kind.into(), |account| account.key)
    }

    /// Whether agents can use more than one account of `kind`.
    #[must_use]
    pub fn has_several(&self, kind: Kind) -> bool {
        self.usable(kind).nth(1).is_some()
    }
}
