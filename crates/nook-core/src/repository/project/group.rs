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

use serde::{Deserialize, Serialize};
use toml::Table;

use super::{DisplayName, Project, ProjectName, Registry, random_suffix};
use crate::Error;
use crate::system::paths::NookDir;

pub use nook_protocol::project::group::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct GroupEntry {
    name: GroupName,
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
        self.groups.insert(id.clone(), GroupEntry { name, unknown });
        Ok(id)
    }

    /// Returns the names of the groups that have no project after `change`, and removes them.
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

/// The `projects` leave the groups that they were in. Returns the group, and the names of the
/// groups that lost their last project and are gone.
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

/// Returns the group as it was and as it is.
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

/// The projects of the group are then in none. Returns the group as it was.
pub fn remove(nook: &NookDir, key: &GroupKey) -> Result<ProjectGroup, Error> {
    Registry::change(nook, |registry| {
        let group = registry.find_group(key)?;
        registry.regroup(|registry| registry.take_out(&group))?;
        Ok(group)
    })
}

/// Changes the display name of `project`, its group, or both in one step. What is `None` stays.
/// Returns the name of the group that lost its last project and is gone, if one did.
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
