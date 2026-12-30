//! Groups of projects, in the project registry.
//!
//! ```toml
//! [groups.group-k3x9]
//! name = "Shop"
//!
//! [projects.my-app-k3x9]
//! git_dir = "/Users/me/src/my-app/.git"
//! group = "group-k3x9"
//! ```
//!
//! The project says in which group it is, so it cannot be in two. The key of a group never
//! changes, so that what a client remembers of it survives a new name. A group has at least
//! one registered project: every change here removes those that have none left, and one that
//! an older nook or a person left behind is not shown.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use toml::Table;
use unicode_normalization::UnicodeNormalization;

use super::{DisplayName, Project, ProjectName, Registry, random_suffix};
use crate::Error;
use crate::paths::NookDir;
use crate::project::lead_may::LeadMay;
use crate::text::is_invisible;

/// What nook calls being in no group, which no group can be called.
pub const NO_GROUP: &str = "no group";

/// The internal name of a group, by the same rules as that of a project.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupId(ProjectName);

impl GroupId {
    pub(crate) fn as_name(&self) -> &ProjectName {
        &self.0
    }
}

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

/// One group in `projects.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct GroupEntry {
    name: GroupName,
    /// What the lead may do without being asked.
    #[serde(default, skip_serializing_if = "LeadMay::is_nothing")]
    pub(super) lead_may: LeadMay,
    #[serde(flatten)]
    unknown: Table,
}

impl Registry {
    /// Every group, in the order in which the first project of each was added.
    #[must_use]
    pub fn groups(&self) -> Vec<ProjectGroup> {
        let mut groups: Vec<ProjectGroup> = Vec::new();
        for Project { name, .. } in self.in_order_added() {
            let id = self.projects[&name].group.as_ref();
            let Some((id, entry)) = id.and_then(|id| self.groups.get_key_value(id)) else {
                continue;
            };
            match groups.iter_mut().find(|group| group.id == *id) {
                Some(group) => group.projects.push(name),
                None => groups.push(ProjectGroup {
                    id: id.clone(),
                    name: entry.name.clone(),
                    projects: vec![name],
                }),
            }
        }
        groups
    }

    /// The group that `key` names.
    pub(super) fn find_group(&self, key: &GroupKey) -> Result<ProjectGroup, Error> {
        let groups = self.groups();
        match key {
            GroupKey::Id(id) => {
                let found = groups.into_iter().find(|group| group.id == *id);
                found.ok_or_else(|| Error::other("this group was removed meanwhile"))
            }
            GroupKey::Name(name) => ProjectGroup::find(groups, name),
        }
    }

    /// Refuses `name` if a group other than `own` has one that looks the same.
    fn ensure_free(&self, name: &GroupName, own: Option<&GroupId>) -> Result<(), Error> {
        let groups = self.groups().into_iter();
        let mut others = groups.filter(|group| Some(&group.id) != own);
        match others.find(|group| group.name.looks_like(name.as_str())) {
            Some(other) => Err(Error::other(format!(
                "there is a group {:?} already",
                other.name.as_str()
            ))),
            None => Ok(()),
        }
    }

    fn insert_group(&mut self, name: GroupName) -> Result<GroupId, Error> {
        self.ensure_free(&name, None)?;
        let id = loop {
            let id: GroupId = format!("group-{}", random_suffix()).parse()?;
            if !self.groups.contains_key(&id) {
                break id;
            }
        };
        let unknown = Table::new();
        self.groups.insert(
            id.clone(),
            GroupEntry {
                name,
                lead_may: LeadMay::default(),
                unknown,
            },
        );
        Ok(id)
    }

    /// Does `change`, and removes the groups that have no project then. Returns their names.
    pub(super) fn regroup<T>(
        &mut self,
        change: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<(T, Vec<GroupName>), Error> {
        let before = self.groups();
        let done = change(self)?;
        let left = self.groups();
        let is_left = |id: &GroupId| left.iter().any(|group| group.id == *id);
        self.groups.retain(|id, _| is_left(id));
        let gone = before.into_iter().filter(|group| !is_left(&group.id));
        Ok((done, gone.map(|group| group.name).collect()))
    }

    fn take_out(&mut self, group: &ProjectGroup) -> Result<(), Error> {
        for project in &group.projects {
            self.update(project, |entry| entry.group = None)?;
        }
        Ok(())
    }
}

/// Makes a group of `projects`, which leave the groups that they were in. Returns it, and the
/// names of the groups that lost their last project and are gone.
///
/// # Errors
///
/// Fails without a project, if there is no such project, if another group has a name that looks
/// the same, and if the registry cannot be read or written.
pub fn add(
    nook: &NookDir,
    name: GroupName,
    projects: &[ProjectName],
) -> Result<(ProjectGroup, Vec<GroupName>), Error> {
    if projects.is_empty() {
        return Err(Error::other("a group needs at least one project"));
    }
    Registry::change(nook, |registry| {
        let (id, gone) = registry.regroup(|registry| {
            let id = registry.insert_group(name)?;
            for project in projects {
                registry.update(project, |entry| entry.group = Some(id.clone()))?;
            }
            Ok(id)
        })?;
        Ok((registry.find_group(&GroupKey::Id(id))?, gone))
    })
}

/// Gives the group `key` another name. Returns it as it was and as it is.
///
/// # Errors
///
/// Fails if there is no such group, if another one has a name that looks the same, and if the
/// registry cannot be read or written.
pub fn rename(
    nook: &NookDir,
    key: &GroupKey,
    name: GroupName,
) -> Result<(ProjectGroup, ProjectGroup), Error> {
    Registry::change(nook, |registry| {
        let old = registry.find_group(key)?;
        registry.ensure_free(&name, Some(&old.id))?;
        let new = ProjectGroup {
            name,
            ..old.clone()
        };
        let entry = registry.groups.entry(new.id.clone());
        entry.and_modify(|entry| entry.name = new.name.clone());
        Ok((old, new))
    })
}

/// Removes the group `key`, whose projects are then in none. Nothing else changes. Returns the
/// group as it was.
///
/// # Errors
///
/// Fails if there is no such group, and if the registry cannot be read or written.
pub fn remove(nook: &NookDir, key: &GroupKey) -> Result<ProjectGroup, Error> {
    Registry::change(nook, |registry| {
        let group = registry.find_group(key)?;
        registry.regroup(|registry| registry.take_out(&group))?;
        Ok(group)
    })
}

/// Changes the display name of `project`, its group, or both in one step. What is `None` stays.
/// Returns the name of the group that lost its last project and is gone, if one did.
///
/// # Errors
///
/// Fails if there is no such project or group, if a new group would look like another one, and
/// if the registry cannot be read or written.
pub fn arrange(
    nook: &NookDir,
    project: &ProjectName,
    name: Option<DisplayName>,
    to: Option<ToGroup>,
) -> Result<Option<GroupName>, Error> {
    Registry::change(nook, |registry| {
        let ((), gone) = registry.regroup(|registry| {
            let group = match to {
                None => registry.find_by_name(project).map(|_| None)?,
                Some(ToGroup::None) => Some(None),
                Some(ToGroup::New(name)) => Some(Some(registry.insert_group(name)?)),
                Some(ToGroup::Existing(key)) => Some(Some(registry.find_group(&key)?.id)),
            };
            registry.update(project, |entry| {
                entry.name = name.or(entry.name.take());
                if let Some(group) = group {
                    entry.group = group;
                }
            })?;
            Ok(())
        })?;
        Ok(gone.into_iter().next())
    })
}

#[cfg(test)]
mod tests;
