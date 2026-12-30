//! `~/.nook/accounts.toml`, which only the daemon changes.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use nook_agent::Kind;
use serde::{Deserialize, Serialize};

use super::{AccountId, AccountKey, AccountName, gone};
use crate::Error;
use crate::run::account::event::AccountUsed;
use crate::system::private;

/// The contents.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct File {
    /// The account that new agents of a kind use, by the name of the kind. A kind that is not
    /// here uses the login that its agent finds by itself.
    #[serde(default)]
    chosen: BTreeMap<String, AccountId>,
    #[serde(default, rename = "account")]
    accounts: Vec<Entry>,
}

/// One account.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Entry {
    pub(super) id: AccountId,
    pub(super) kind: Kind,
    pub(super) name: AccountName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unfinished: Option<Unfinished>,
}

/// What is not over yet. The next daemon goes on with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unfinished {
    /// Nobody has signed in yet.
    Adding,
    /// The agent is to sign out.
    Removing,
    /// Nobody is signed in anymore, and the home is to be deleted.
    Deleting,
}

impl From<&Entry> for AccountUsed {
    fn from(entry: &Entry) -> Self {
        Self {
            id: entry.id,
            name: entry.name.clone(),
        }
    }
}

impl File {
    /// Reads the file at `path`. Without it, there are no accounts.
    pub(super) fn load(path: &Path) -> Result<Self, Error> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|error| Error::other(format!("invalid {}: {error}", path.display()))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => {
                let what = format!("could not read {}", path.display());
                Err(Error::failed(what, error))
            }
        }
    }

    pub(super) fn save(&self, path: &Path) -> Result<(), Error> {
        let what = || format!("could not write {}", path.display());
        let text = toml::to_string(self).map_err(|error| Error::failed(what(), error))?;
        private::replace(path, text.as_bytes()).map_err(|error| Error::failed(what(), error))
    }

    /// The accounts of `kind`, also those that are unfinished.
    pub(super) fn of(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        let accounts = self.accounts.iter();
        accounts.filter(move |it| it.kind == kind)
    }

    /// The account `id`, unless it is gone. One that is being removed is not, because it stays if
    /// its agent cannot sign out. Once its home is to be deleted, nothing brings it back.
    pub(super) fn there(&self, kind: Kind, id: AccountId) -> Option<&Entry> {
        let mut accounts = self.of(kind);
        accounts.find(|it| it.id == id && it.unfinished != Some(Unfinished::Deleting))
    }

    /// The account `id`, unless it is unfinished.
    pub(super) fn ready(&self, kind: Kind, id: AccountId) -> Option<&Entry> {
        let mut ready = self.of(kind).filter(|it| it.unfinished.is_none());
        ready.find(|it| it.id == id)
    }

    /// Fails, with why, if nobody can use the account `id`.
    fn ensure_ready(&self, kind: Kind, id: AccountId) -> Result<(), Error> {
        if self.ready(kind, id).is_some() {
            return Ok(());
        }
        let left = self.of(kind).find(|it| it.id == id).ok_or_else(gone)?;
        Err(Error::other(format!(
            "adding or removing the account {:?} did not come to its end; it can only be removed",
            left.name.as_str()
        )))
    }

    /// Those that are being added or removed.
    pub(super) fn unfinished(&self) -> impl Iterator<Item = (AccountKey, Unfinished)> {
        self.accounts.iter().filter_map(|it| {
            let (kind, id) = (it.kind, Some(it.id));
            Some((AccountKey { kind, id }, it.unfinished?))
        })
    }

    /// The account that a new agent of `kind` uses, or `None` for the login that the agent finds
    /// by itself. That also takes the place of one that is being removed.
    pub(super) fn chosen(&self, kind: Kind) -> Result<Option<&Entry>, Error> {
        let named = self.named(kind)?;
        Ok(named.filter(|it| it.unfinished.is_none()))
    }

    /// The account that the person has chosen for `kind`, also if it is unfinished.
    pub(super) fn named(&self, kind: Kind) -> Result<Option<&Entry>, Error> {
        let Some(&id) = self.chosen.get(kind.name()) else {
            return Ok(None);
        };
        let chosen = self.of(kind).find(|it| it.id == id);
        // Only a person who changed the file can have done that.
        let chosen = chosen.ok_or_else(|| {
            Error::other(format!(
                "the account that new agents of {} use is not there anymore; take the line {} out \
                 of [chosen] in accounts.toml in the directory of Nook",
                kind.title(),
                kind.name()
            ))
        })?;
        Ok(Some(chosen))
    }

    pub(super) fn choose(&mut self, AccountKey { kind, id }: AccountKey) -> Result<(), Error> {
        let Some(id) = id else {
            self.chosen.remove(kind.name());
            return Ok(());
        };
        self.ensure_ready(kind, id)?;
        self.chosen.insert(kind.name().to_owned(), id);
        Ok(())
    }

    /// Adds an account in which nobody has signed in yet.
    pub(super) fn add(
        &mut self,
        kind: Kind,
        id: AccountId,
        name: AccountName,
    ) -> Result<(), Error> {
        self.ensure_free(kind, id, &name)?;
        self.accounts.push(Entry {
            id,
            kind,
            name,
            unfinished: Some(Unfinished::Adding),
        });
        Ok(())
    }

    pub(super) fn rename(
        &mut self,
        kind: Kind,
        id: AccountId,
        name: AccountName,
    ) -> Result<(), Error> {
        self.ensure_ready(kind, id)?;
        self.ensure_free(kind, id, &name)?;
        self.entry(kind, id)?.name = name;
        Ok(())
    }

    pub(super) fn forget(&mut self, id: AccountId) {
        self.accounts.retain(|it| it.id != id);
        self.chosen.retain(|_, chosen| *chosen != id);
    }

    pub(super) fn entry(&mut self, kind: Kind, id: AccountId) -> Result<&mut Entry, Error> {
        let mut accounts = self.accounts.iter_mut();
        let entry = accounts.find(|it| it.id == id && it.kind == kind);
        entry.ok_or_else(gone)
    }

    /// Fails if another account of `kind` than `id` has this `name`. One that is being removed
    /// still has it, because it stays if the agent cannot sign out.
    fn ensure_free(&self, kind: Kind, id: AccountId, name: &AccountName) -> Result<(), Error> {
        let mut others = self.of(kind).filter(|it| it.id != id);
        let Some(other) = others.find(|it| it.name == *name) else {
            return Ok(());
        };
        let (title, name) = (kind.title(), name.as_str());
        Err(Error::other(if other.unfinished.is_some() {
            format!(
                "adding or removing another account {name:?} of {title} is not over yet; try \
                 again in a moment, or remove it if it is still listed"
            )
        } else {
            format!("there is an account {name:?} of {title} already")
        }))
    }
}
