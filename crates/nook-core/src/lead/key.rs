//! Whose lead it is, and which projects it reads.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::error::describe;
use crate::project::group::{GroupId, GroupName};
use crate::project::{ProjectName, Registry};
use crate::reach::{Reach, Reached};

/// Whose lead it is. A project and a group can have the same name, so the kind is always there, on
/// the disk too. A group is meant by its ID, which stays when it gets another name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeadKey {
    Project(ProjectName),
    Group(GroupId),
}

impl From<ProjectName> for LeadKey {
    fn from(name: ProjectName) -> Self {
        Self::Project(name)
    }
}

impl From<GroupId> for LeadKey {
    fn from(id: GroupId) -> Self {
        Self::Group(id)
    }
}

impl fmt::Display for LeadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind(), self.name())
    }
}

impl LeadKey {
    /// What it is the lead of, in a word.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Project(_) => "project",
            Self::Group(_) => "group",
        }
    }

    /// The internal name of the project or the group.
    #[must_use]
    pub fn name(&self) -> &ProjectName {
        match self {
            Self::Project(name) => name,
            Self::Group(id) => id.as_name(),
        }
    }

    pub(crate) fn is_group(&self) -> bool {
        matches!(self, Self::Group(_))
    }

    /// The command that talks with it.
    pub(crate) fn command(&self) -> String {
        match self {
            Self::Project(_) => "nook lead".to_owned(),
            Self::Group(id) => format!("nook lead --group {id}"),
        }
    }

    /// What it is in `registry` now.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or group anymore, and only then.
    pub(crate) fn owner(&self, registry: &Registry) -> Result<Owner, Error> {
        let as_called = |name: &ProjectName| {
            let project = registry.find_by_name(name)?;
            let (label, name) = (registry.label(&project), project.name);
            Ok::<_, Error>(Reached { name, label })
        };
        match self {
            Self::Project(name) => {
                let project = as_called(name)?;
                Ok(Owner {
                    label: project.label.clone(),
                    group: None,
                    projects: vec![project],
                })
            }
            Self::Group(id) => {
                let mut groups = registry.groups().into_iter();
                let group = groups.find(|group| group.id == *id);
                let group = group.ok_or_else(|| Error::other("there is no such group anymore"))?;
                let projects = group.projects.iter().map(as_called);
                Ok(Owner {
                    label: group.name.to_string(),
                    projects: projects.collect::<Result<_, _>>()?,
                    group: Some(group.name),
                })
            }
        }
    }

    /// What the agent of a task reads that this lead makes in `project`, if that is not only its own
    /// project: all of the group. The caller holds what keeps the group as it is until the task is
    /// made.
    ///
    /// # Errors
    ///
    /// Fails if the project is not one of those that this lead reads now.
    pub(crate) fn reach(
        &self,
        registry: &Registry,
        project: &ProjectName,
    ) -> Result<Option<Reach>, Error> {
        let owner = { self.owner(registry) }
            .map_err(|error| Error::other(format!("no task was made: {}", describe(&error))))?;
        if !owner.has(project) {
            return Err(Error::other(format!(
                "no task was made, because the project {project} is not in the {} {} anymore",
                self.kind(),
                owner.label
            )));
        }
        let (group, projects) = (owner.group, owner.projects);
        Ok(group.filter(|_| projects.len() > 1).map(|group| Reach {
            group: Some(group),
            projects,
        }))
    }
}

/// The project or the group of a lead, as it is registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Owner {
    /// What a person reads for it.
    pub(crate) label: String,
    /// The name of the group, if it is one.
    pub(crate) group: Option<GroupName>,
    /// What the lead reads, in the order in which the projects were added.
    pub(crate) projects: Vec<Reached>,
}

impl Owner {
    pub(crate) fn has(&self, project: &ProjectName) -> bool {
        self.projects.iter().any(|it| it.name == *project)
    }
}

#[cfg(test)]
mod tests;
