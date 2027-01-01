use tokio::sync::watch;

use super::Scheduler;
use super::projects::listed;
use crate::Error;
use crate::repository::project::protocol::{ArrangedProject, ChangedGroup, ProjectList};
use crate::repository::project::{DisplayName, ProjectName, Registry, group};

use crate::run::lead::Held;
use crate::system::error::describe;

use group::{GroupKey, GroupName, MayGo, ProjectGroup, ToGroup};

#[derive(Debug)]
pub struct ProjectsWatcher {
    changed: watch::Receiver<()>,
    scheduler: Scheduler,
}

impl ProjectsWatcher {
    /// A registry that cannot be read is passed over: the requests about it say so.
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

    pub(crate) fn projects_changed(&self) {
        self.0.projects_changed.send_replace(());
    }

    /// Does `change`, which asks about each group that would be gone. That is refused while the lead
    /// of such a group does something. Otherwise, its conversation ends with the group.
    async fn change_groups<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Self, MayGo<'_>) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        self.lead_goes_on(async move |this| {
            let changed = this.blocking(move |this| {
                let mut held = Vec::new();
                let done = change(this, &mut |group| this.hold_lead(group, &mut held))?;
                this.projects_changed();
                Ok::<_, Error>((done, held))
            });
            let (done, held) = changed.await?;
            this.end_held(held).await;
            Ok(done)
        })
        .await
    }

    pub(super) fn hold_lead(
        &self,
        group: &ProjectGroup,
        held: &mut Vec<Held>,
    ) -> Result<(), Error> {
        held.push(self.0.leads.hold(&group.id, &group.name)?);
        Ok(())
    }

    /// What is left of one that cannot be stopped is for the next start of the daemon.
    pub(super) async fn end_held(&self, held: Vec<Held>) {
        for Held { of, seat, alone } in held {
            if let Err(error) = self.end_lead(&of, &seat).await {
                let error = describe(&error);
                tracing::warn!(%of, error, "something of a lead is left");
            }
            drop(alone);
        }
    }

    pub(crate) async fn arrange_project(
        &self,
        project: ProjectName,
        name: Option<DisplayName>,
        to: Option<ToGroup>,
    ) -> Result<ArrangedProject, Error> {
        self.change_groups(move |this, may_go| {
            let removed_group = group::arrange(&this.0.nook, &project, name, to, may_go)?;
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

    pub(crate) async fn add_group(
        &self,
        name: GroupName,
        projects: Vec<ProjectName>,
    ) -> Result<ChangedGroup, Error> {
        self.change_groups(move |this, may_go| {
            let (group, removed_groups) = group::add(&this.0.nook, name, &projects, may_go)?;
            Ok(ChangedGroup {
                group,
                old_name: None,
                removed_groups,
            })
        })
        .await
    }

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

    pub(crate) async fn remove_group(&self, key: GroupKey) -> Result<ChangedGroup, Error> {
        self.change_groups(move |this, may_go| {
            let group = group::remove(&this.0.nook, &key, may_go)?;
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
