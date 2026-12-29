//! What the lead of a project or a group may do without being asked. Only a person sets it, and it
//! is in the registry of Nook, because a file of a repository is written by others.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::lead::key::LeadKey;
use crate::paths::NookDir;
use crate::project::Registry;
use crate::project::group::GroupKey;

#[cfg(test)]
mod tests;

/// What the lead does with the issues that can begin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromIssues {
    #[default]
    Off,
    /// It writes a list, from which the person chooses.
    Suggest,
    /// It adds the tasks itself.
    Add,
}

/// Both parts are off until a person turns them on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeadMay {
    pub issues: FromIssues,
    /// Whether it takes the next step for a task that needs a person, if that is a small one.
    pub small_things: bool,
}

impl LeadMay {
    #[must_use]
    pub fn is_nothing(&self) -> bool {
        *self == Self::default()
    }

    /// What it does, for a person: one text for each part that is on.
    #[must_use]
    pub fn does(&self) -> Vec<&'static str> {
        let issues = match self.issues {
            FromIssues::Off => None,
            FromIssues::Suggest => Some("suggests tasks from issues"),
            FromIssues::Add => Some("adds tasks from issues"),
        };
        let small_things = self.small_things.then_some("deals with small things");
        issues.into_iter().chain(small_things).collect()
    }
}

impl Registry {
    /// What the lead `key` may do. Nothing if its project or group is not in Nook.
    #[must_use]
    pub fn lead_may(&self, key: &LeadKey) -> LeadMay {
        let set = match key {
            LeadKey::Project(name) => {
                let entry = self.projects.get(name);
                let entry = entry.filter(|entry| entry.removed_at_ms.is_none());
                entry.map(|entry| entry.lead_may)
            }
            LeadKey::Group(id) => {
                let is_shown = self.groups().iter().any(|group| group.id == *id);
                let entry = self.groups.get(id).filter(|_| is_shown);
                entry.map(|entry| entry.lead_may)
            }
        };
        set.unwrap_or_default()
    }
}

/// Sets what the lead `key` may do. Returns what it was allowed before.
///
/// # Errors
///
/// Fails if there is no such project or group, and if the registry cannot be read or written.
pub fn set(nook: &NookDir, key: &LeadKey, may: LeadMay) -> Result<LeadMay, Error> {
    change(nook, key, |it| *it = may).map(|(before, _)| before)
}

/// Lets `change` say what the lead `key` may do. Returns what it was allowed before, and what it is now.
///
/// # Errors
///
/// Fails as [`set`] does.
pub(crate) fn change(
    nook: &NookDir,
    key: &LeadKey,
    change: impl FnOnce(&mut LeadMay),
) -> Result<(LeadMay, LeadMay), Error> {
    Registry::change(nook, |registry| {
        let before = registry.lead_may(key);
        let mut may = before;
        change(&mut may);
        match key {
            LeadKey::Project(name) => {
                registry.update(name, |entry| entry.lead_may = may)?;
            }
            LeadKey::Group(id) => {
                registry.find_group(&GroupKey::Id(id.clone()))?;
                let entry = registry.groups.entry(id.clone());
                entry.and_modify(|entry| entry.lead_may = may);
            }
        }
        Ok((before, may))
    })
}
