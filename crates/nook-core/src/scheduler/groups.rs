//! What a client changes in the groups of projects, and how every client hears of it.

use tokio::sync::watch;

use super::Scheduler;
use super::lead::Marks;
use super::projects::listed;
use crate::Error;
use crate::project::protocol::{ArrangedProject, ChangedGroup, ProjectList};
use crate::project::{DisplayName, ProjectName, Registry, group};

use group::{GroupKey, GroupName, ToGroup};

/// A client that follows the projects.
#[derive(Debug)]
pub struct ProjectsWatcher {
    changed: watch::Receiver<()>,
    marks: Marks,
    /// What the client has.
    list: Option<ProjectList>,
    scheduler: Scheduler,
}

impl ProjectsWatcher {
    /// The projects as they are now, and then each time that they were changed or that one of their
    /// leads stands in another way. A registry that cannot be read is passed over: the requests about
    /// it say so.
    pub(crate) async fn next(&mut self) -> ProjectList {
        loop {
            tokio::select! {
                biased;
                // It fails only if the sender is gone, which `self` has.
                _ = self.changed.changed() => {
                    // What the client has is not so anymore, also if the new one cannot be read.
                    self.list = None;
                    self.marks.projects_changed().await;
                }
                () = self.marks.changed() => {}
            }
            let is_new = self.list.is_none();
            if is_new {
                self.list = self.scheduler.projects(None).await.ok();
            }
            if let Some(list) = &mut self.list {
                let leads = self.marks.of(list);
                if is_new || list.leads != leads {
                    list.leads = leads;
                    return list.clone();
                }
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
            marks: Marks::new(self.clone()),
            list: None,
            scheduler: self.clone(),
        }
    }

    /// Tells every client that follows the projects that they are others now.
    pub(crate) fn projects_changed(&self) {
        self.0.projects_changed.send_replace(());
    }

    /// Lets `change` change which projects the groups have, while no task is made that may read those of
    /// its group. The leads that know more than their group has then end their conversations.
    fn change_groups<T>(&self, change: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        let running = self.running();
        let before = Registry::load(&self.0.nook)?;
        let changed = change()?;
        self.note_gone(&before);
        drop(running);
        self.projects_changed();
        self.look_after_groups();
        Ok(changed)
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
            let removed_group =
                this.change_groups(|| group::arrange(&this.0.nook, &project, name, to))?;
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
            let (group, removed_groups) =
                this.change_groups(|| group::add(&this.0.nook, name, &projects))?;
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
            let group = this.change_groups(|| group::remove(&this.0.nook, &key))?;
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
