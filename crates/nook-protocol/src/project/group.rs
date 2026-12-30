//! Groups of projects: their names, and which one a client means.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::ProjectName;
use crate::Error;
use crate::text::is_invisible;

/// What nook calls being in no group, which no group can be called.
pub const NO_GROUP: &str = "no group";

/// The internal name of a group, by the same rules as that of a project.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(ProjectName);

impl From<ProjectName> for GroupId {
    fn from(name: ProjectName) -> Self {
        Self(name)
    }
}

impl FromStr for GroupId {
    type Err = Error;

    fn from_str(id: &str) -> Result<Self, Error> {
        id.parse().map(Self)
    }
}

impl fmt::Display for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The name of a group as people see it, without the spaces around it. It has something to
/// see and no control character, and no two groups have names that look the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct GroupName(String);

impl GroupName {
    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether a person could take `other` for this name.
    #[must_use]
    pub fn looks_like(&self, other: &str) -> bool {
        look(&self.0) == look(other)
    }
}

/// What `name` has in common with every name that looks like it: upper and lower case, full
/// and half width, an accent of its own or in the letter, the number of spaces, and characters
/// that nobody sees make no difference. Letters of two scripts that share a shape do.
fn look(name: &str) -> String {
    let seen: String = name
        .nfkc()
        .filter(|&char| !is_invisible(char))
        // To upper case first, because some letters have two lower case forms.
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfkc()
        .collect();
    seen.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl FromStr for GroupName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        let name = name.trim();
        let invalid = |reason| {
            Err(Error::other(format!(
                "invalid group name {name:?}: {reason}"
            )))
        };
        let look = look(name);
        if name.chars().any(char::is_control) {
            invalid("it contains a control character")
        } else if look.is_empty() {
            invalid("it is blank")
        } else if look == NO_GROUP {
            invalid("that is what a project without a group says")
        } else {
            Ok(Self(name.to_owned()))
        }
    }
}

impl TryFrom<String> for GroupName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        name.parse()
    }
}

impl fmt::Display for GroupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A group, and the projects in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectGroup {
    pub id: GroupId,
    pub name: GroupName,
    /// In the order in which they were added to nook. There is at least one.
    pub projects: Vec<ProjectName>,
}

impl ProjectGroup {
    /// The one of `groups` that a person calls `name`. It only has to look like the name, or be the
    /// internal one.
    ///
    /// # Errors
    ///
    /// Fails if none is called that, and names those that there are.
    pub fn find(groups: Vec<Self>, name: &str) -> Result<Self, Error> {
        let known: Vec<_> = { groups.iter() }
            .map(|group| format!("{:?}", group.name.as_str()))
            .collect();
        { groups.into_iter() }
            .find(|group| group.name.looks_like(name) || group.id.0.as_str() == name)
            .ok_or_else(|| {
                let there_are = if known.is_empty() {
                    "there is none yet".to_owned()
                } else {
                    format!("the groups are {}", known.join(", "))
                };
                Error::other(format!(
                    "there is no group {name:?}; {there_are}; to make one, run \
                     `nook group add {name:?}` in a project"
                ))
            })
    }
}

/// How a client names a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKey {
    Id(GroupId),
    /// What a person calls it. It only has to look like the name, or be the internal one.
    Name(String),
}

/// Where a project goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToGroup {
    /// Into a group that there is.
    Existing(GroupKey),
    /// Into a new group with this name.
    New(GroupName),
    /// Out of its group.
    None,
}

#[cfg(test)]
mod tests;
