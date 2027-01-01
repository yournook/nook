//! The internal name of a project is a [`ProjectName`], and the one for people a [`DisplayName`].

use std::ffi::OsStr;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::Error;

pub mod group;
pub mod protocol;

pub const MAX_NAME_LEN: usize = 64;
pub const FALLBACK_NAME: &str = "project";

/// It is also a directory name under `~/.nook`. Uppercase is not allowed because names that differ
/// only in case would share a directory on a case-insensitive file system.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProjectName(String);

impl ProjectName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ProjectName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        let invalid =
            |reason: &'static str| Error::other(format!("invalid project name {name:?}: {reason}"));
        let Some(first) = name.bytes().next() else {
            return Err(invalid("it is empty"));
        };
        if name.len() > MAX_NAME_LEN {
            return Err(invalid("it is longer than 64 bytes"));
        }
        if !name
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.'))
        {
            return Err(invalid(
                "use only lowercase letters a-z, digits, '-', '_' and '.'",
            ));
        }
        if !first.is_ascii_alphanumeric() {
            return Err(invalid("it must start with a letter or a digit"));
        }
        Ok(Self(name.to_owned()))
    }
}

impl TryFrom<String> for ProjectName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        name.parse()
    }
}

impl From<ProjectName> for String {
    fn from(name: ProjectName) -> Self {
        name.0
    }
}

impl fmt::Display for ProjectName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The name of a project as people see it. Projects may share one, and it is never used in a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct DisplayName(String);

impl DisplayName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn from_folder(folder: &OsStr) -> Self {
        let name: String = folder
            .to_string_lossy()
            .chars()
            .map(|char| if char.is_control() { '\u{FFFD}' } else { char })
            .collect();
        if name.trim().is_empty() {
            Self(FALLBACK_NAME.to_owned())
        } else {
            Self(name)
        }
    }
}

impl FromStr for DisplayName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        let invalid =
            |reason: &'static str| Error::other(format!("invalid project name {name:?}: {reason}"));
        if name.trim().is_empty() {
            return Err(invalid("it is blank"));
        }
        if name.chars().any(char::is_control) {
            return Err(invalid("it contains a control character"));
        }
        Ok(Self(name.to_owned()))
    }
}

impl TryFrom<String> for DisplayName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        name.parse()
    }
}

impl From<&ProjectName> for DisplayName {
    fn from(name: &ProjectName) -> Self {
        Self(name.0.clone())
    }
}

impl fmt::Display for DisplayName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// The internal name, which never changes.
    pub name: ProjectName,
    pub display_name: DisplayName,
    /// The Git directory shared by all worktrees, as `find_repository` returned it, unless the
    /// registry was edited by hand.
    pub git_dir: PathBuf,
}

#[cfg(test)]
mod tests;
