//! What a client changes in the groups of projects, and how every client hears of it.

use tokio::sync::watch;

use super::Scheduler;
use super::projects::listed;
use crate::Error;
use crate::repository::project::protocol::{ArrangedProject, ChangedGroup, ProjectList};
use crate::repository::project::{DisplayName, ProjectName, Registry, group};

use group::{GroupKey, GroupName, ToGroup};

/// A client that follows the projects.
#[derive(Debug)]
pub struct ProjectsWatcher {
    changed: watch::Receiver<()>,
    scheduler: Scheduler,
}

impl ProjectsWatcher {
    /// The projects as they are now, and then each time that they were changed. A registry that
    /// cannot be read is passed over: the requests about it say so.
    pub(crate) async fn next(&mut self) -> ProjectList {
        loop {
            // It fails only if the sender is gone, which `self` has.
            let _ = self.changed.changed().await;
            if let Ok(list) = self.scheduler.projects(None).await {
                return list;
            }
        }
    }
}

impl Scheduler {
    pub(crate) fn watch_projects(&self) -> ProjectsWatcher {
        let mut changed = self.0.projects_changed.subscribe();
        changed.mark_changed();
        ProjectsWatcher {
            changed,
            scheduler: self.clone(),
        }
    }

    /// Tells every client that follows the projects that they are others now.
    pub(crate) fn projects_changed(&self) {
        self.0.projects_changed.send_replace(());
    }

    /// Changes the name of `project`, its group, or both, as [`group::arrange`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`group::arrange`].
    pub(crate) async fn arrange_project(
        &self,
        project: ProjectName,
        name: Option<DisplayName>,
        to: Option<ToGroup>,
    ) -> Result<ArrangedProject, Error> {
        self.blocking(move |this| {
            let removed_group = group::arrange(&this.0.nook, &project, name, to)?;
            this.projects_changed();
            let registry = Registry::load(&this.0.nook)?;
            let mut groups = registry.groups().into_iter();
            let group = groups.find(|group| group.projects.contains(&project));
            Ok(ArrangedProject {
                listed: listed(&registry, registry.find_by_name(&project)?),
                group: group.map(|group| group.name),
                removed_group,
            })
        })
        .await
    }

    /// Makes a group, as [`group::add`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`group::add`].
    pub(crate) async fn add_group(
        &self,
        name: GroupName,
        projects: Vec<ProjectName>,
    ) -> Result<ChangedGroup, Error> {
        self.blocking(move |this| {
            let (group, removed_groups) = group::add(&this.0.nook, name, &projects)?;
            this.projects_changed();
            Ok(ChangedGroup {
                group,
                old_name: None,
                removed_groups,
            })
        })
        .await
    }

    /// Renames a group, as [`group::rename`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`group::rename`].
    pub(crate) async fn rename_group(
        &self,
        key: GroupKey,
        name: GroupName,
    ) -> Result<ChangedGroup, Error> {
        self.blocking(move |this| {
            let (old, group) = group::rename(&this.0.nook, &key, name)?;
            this.projects_changed();
            Ok(ChangedGroup {
                group,
                old_name: Some(old.name),
                removed_groups: Vec::new(),
            })
        })
        .await
    }

    /// Removes a group and none of its projects, as [`group::remove`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`group::remove`].
    pub(crate) async fn remove_group(&self, key: GroupKey) -> Result<ChangedGroup, Error> {
        self.blocking(move |this| {
            let group = group::remove(&this.0.nook, &key)?;
            this.projects_changed();
            Ok(ChangedGroup {
                group,
                old_name: None,
                removed_groups: Vec::new(),
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests;
