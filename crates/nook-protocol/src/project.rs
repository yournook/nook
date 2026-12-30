//! The names of a project, and what clients see of the projects.
//!
//! The internal name is a [`ProjectName`], and the one for people is a [`DisplayName`].

use std::ffi::OsStr;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::Error;

pub mod group;
pub mod protocol;

pub const MAX_NAME_LEN: usize = 64;
/// The name of a project that has no usable name of its own.
pub const FALLBACK_NAME: &str = "project";

/// A valid internal project name.
///
/// It is also a directory name under `~/.nook`, so it is limited to lowercase
/// ASCII letters, digits, `-`, `_` and `.`, starts with a letter or a digit,
/// and is at most 64 bytes long. Uppercase is not allowed because names that
/// differ only in case would share a directory on a case-insensitive file
/// system. `register` makes one from the name of the folder.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProjectName(String);

impl ProjectName {
    /// The name as a string.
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

/// The name of a project as people see it.
///
/// It may contain any characters except control characters, and it is not
/// shortened or trimmed, but it must not be blank. Projects may share one. It
/// is not used in a path, so it can change at any time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct DisplayName(String);

impl DisplayName {
    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name of a folder, made valid: bytes that are not UTF-8 and control
    /// characters become U+FFFD, and a blank name becomes `project`.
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

/// An internal name is always a valid display name.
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

/// A registered project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// The internal name the project is registered under. It never changes.
    pub name: ProjectName,
    /// The name shown to people. It is the name of the folder until it is
    /// changed, and another project may have the same one.
    pub display_name: DisplayName,
    /// The Git directory shared by all worktrees of the repository. It is as
    /// `find_repository` returned it, unless the registry was edited by hand.
    pub git_dir: PathBuf,
}

#[cfg(test)]
mod tests;
