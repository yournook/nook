//! The kinds of agents that Nook knows.

use std::fmt;
use std::ops::Deref;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Adapter;
use crate::claude_code::ClaudeCode;
use crate::codex::Codex;
use crate::opencode::OpenCode;

/// Every kind that the user can name. The first is the one that `nook init` writes unless the
/// user chooses another one.
const ADAPTERS: &[&dyn Adapter] = &[&ClaudeCode, &Codex, &OpenCode];

/// The kind of an agent, which is its [`Adapter`]. In files and messages it is the name of
/// that.
#[derive(Clone, Copy)]
pub struct Kind(&'static dyn Adapter);

impl Kind {
    /// The kind that `adapter` is about. A user can name it only if it is in `ADAPTERS` too.
    #[must_use]
    pub const fn new(adapter: &'static dyn Adapter) -> Self {
        Self(adapter)
    }

    /// Every kind that the user can name, always in the same order.
    pub fn all() -> impl Iterator<Item = Self> {
        ADAPTERS.iter().copied().map(Self)
    }

    /// The kind of the agent that `nook init` writes unless the user chooses another one.
    #[must_use]
    pub fn of_template() -> Self {
        Self(ADAPTERS[0])
    }

    /// The kind whose installed program `command` is. An agent without a kind probably is of
    /// that kind, but nobody knows, because a wrapper can have any name. A relative path
    /// names a wrapper in the worktree.
    #[must_use]
    pub fn suggested(command: &str) -> Option<Self> {
        let path = Path::new(command);
        Self::all().find(|kind| {
            let program = kind.program();
            path.file_name().is_some_and(|name| name == program)
                && (path.is_absolute() || command == program)
        })
    }
}

impl Deref for Kind {
    type Target = dyn Adapter;

    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl PartialEq for Kind {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Kind {}

impl fmt::Debug for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Kind({:?})", self.name())
    }
}

/// A `kind` that Nook does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownKind(String);

impl fmt::Display for UnknownKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known: Vec<_> = Kind::all()
            .map(|kind| format!("{:?}", kind.name()))
            .collect();
        write!(
            f,
            "unknown kind {:?}, expected one of: {}; an agent of any other kind has no `kind`",
            self.0,
            known.join(", ")
        )
    }
}

impl std::error::Error for UnknownKind {}

impl FromStr for Kind {
    type Err = UnknownKind;

    fn from_str(name: &str) -> Result<Self, UnknownKind> {
        Self::all()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| UnknownKind(name.to_owned()))
    }
}

impl Serialize for Kind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        name.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests;
