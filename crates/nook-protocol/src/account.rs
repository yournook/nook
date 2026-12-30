//! The accounts with which the agents of one kind work, as clients and events name them.

use std::fmt;
use std::str::FromStr;

use nook_agent::Kind;
use serde::{Deserialize, Serialize};

pub use list::{AccountList, AccountReport, Override, Script};

pub mod event;
pub mod list;

/// The name of the account whose login the agent finds by itself.
pub const DEFAULT: &str = "default";

/// The most characters of a name, which is in the last row of the board.
const NAME_LIMIT: usize = 20;

/// Names the home of an account, and never changes. On macOS, Claude Code finds a login by the
/// path of the home, so this is in the path and the name that the user can change is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(u32);

impl From<u32> for AccountId {
    fn from(id: u32) -> Self {
        Self(id)
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08x}", self.0)
    }
}

impl From<AccountId> for String {
    fn from(id: AccountId) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for AccountId {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let id = u32::from_str_radix(&text, 16).map(Self).ok();
        // Only the form in which it is written, because it names a directory.
        id.filter(|id| id.to_string() == text)
            .ok_or_else(|| format!("{text:?} is not the ID of an account"))
    }
}

/// An account, as requests name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountKey {
    pub kind: Kind,
    /// `None` for [`DEFAULT`].
    #[serde(rename = "account", default, skip_serializing_if = "Option::is_none")]
    pub id: Option<AccountId>,
}

/// The account [`DEFAULT`] of a kind.
impl From<Kind> for AccountKey {
    fn from(kind: Kind) -> Self {
        Self { kind, id: None }
    }
}

/// The name of an account: letters, digits, spaces, and `-_.@+`, at most 20 of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountName(String);

impl AccountName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for AccountName {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        let name = name.trim();
        let is_known = |char: char| char.is_alphanumeric() || " -_.@+".contains(char);
        let why = if name.is_empty() {
            "it is blank".to_owned()
        } else if name.chars().count() > NAME_LIMIT {
            format!("it has more than {NAME_LIMIT} characters")
        } else if !name.chars().all(is_known) {
            "use only letters, digits, spaces, and -_.@+".to_owned()
        } else if name == DEFAULT {
            "that is the login that is there without Nook".to_owned()
        } else {
            return Ok(Self(name.to_owned()));
        };
        Err(format!("invalid account name {name:?}: {why}"))
    }
}

impl TryFrom<String> for AccountName {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        name.parse()
    }
}

impl From<AccountName> for String {
    fn from(name: AccountName) -> Self {
        name.0
    }
}

#[cfg(test)]
mod tests;
