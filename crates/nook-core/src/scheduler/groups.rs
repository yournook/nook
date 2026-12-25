//! What a client changes in the groups of projects, and how every client hears of it.

use tokio::sync::watch;

use super::Scheduler;
use super::projects::listed;
use crate::Error;
use crate::project::protocol::{ArrangedProject, ChangedGroup, ProjectList};
use crate::project::{DisplayName, ProjectName, Registry, group};

use group::{GroupKey, GroupName, ToGroup};

/// A client that follows the projects.
#[derive(Debug)]
pub struct ProjectsWatcher {
    changed: watch::Receiver<()>,
    scheduler: Scheduler,
}

impl ProjectsWatcher {
    /// The projects as they are now, and then each time that they were changed. A registry
    /// that cannot be read is passed over: the requests about it say so.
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
mod tests {
    use nook_test_support::TestRepo;

    use crate::project::protocol::{GroupKey, ProjectList, ToGroup};
    use crate::scheduler::fixture::App;
    use crate::scheduler::groups::ProjectsWatcher;

    fn groups(list: &ProjectList) -> Vec<(&str, usize)> {
        let groups = list.groups.iter();
        groups
            .map(|group| (group.name.as_str(), group.projects.len()))
            .collect()
    }

    /// The groups that the client hears of, which must have changed.
    async fn hears(watcher: &mut ProjectsWatcher) -> Vec<(String, usize)> {
        assert!(watcher.changed.has_changed().unwrap(), "nobody told it");
        let list = watcher.next().await;
        let groups = groups(&list).into_iter();
        groups
            .map(|(name, count)| (name.to_owned(), count))
            .collect()
    }

    #[tokio::test]
    async fn every_change_of_a_project_or_a_group_reaches_the_clients_that_follow_them() {
        let app = App::new("");
        let (it, project) = (&app.scheduler, || app.project.clone());
        let shop = || GroupKey::Name("shop".to_owned());
        let name = |name: &str| name.parse().unwrap();
        let mut watcher = it.watch_projects();
        assert_eq!(hears(&mut watcher).await, []);
        assert!(!watcher.changed.has_changed().unwrap());

        let made = it.add_group(name("shop"), vec![project()]).await.unwrap();
        assert_eq!(made.group.projects, [project()]);
        assert_eq!(hears(&mut watcher).await, [("shop".to_owned(), 1)]);

        let renamed = it.rename_group(shop(), name("Shop")).await.unwrap();
        assert_eq!(renamed.old_name, Some(name("shop")));
        assert_eq!(hears(&mut watcher).await, [("Shop".to_owned(), 1)]);

        let new = Some(ToGroup::New(name("two")));
        let arranged = it.arrange_project(project(), None, new).await.unwrap();
        assert_eq!(arranged.group, Some(name("two")));
        assert_eq!(arranged.removed_group, Some(name("Shop")));
        assert_eq!(hears(&mut watcher).await, [("two".to_owned(), 1)]);

        it.rename_project(project(), "App".parse().unwrap())
            .await
            .unwrap();
        hears(&mut watcher).await;
        let two = GroupKey::Name("two".to_owned());
        it.remove_group(two).await.unwrap();
        assert_eq!(hears(&mut watcher).await, []);
        assert!(it.remove_group(shop()).await.is_err());
        assert!(!watcher.changed.has_changed().unwrap(), "nothing changed");
    }

    #[tokio::test]
    async fn a_removed_project_takes_its_group_along_and_the_clients_hear_of_it() {
        let app = App::new("");
        let it = &app.scheduler;
        it.add_group("shop".parse().unwrap(), vec![app.project.clone()])
            .await
            .unwrap();
        let mut watcher = it.watch_projects();
        hears(&mut watcher).await;

        let gone = it.remove_project(app.project.clone()).await.unwrap();

        assert_eq!(gone, Some("shop".parse().unwrap()));
        assert_eq!(hears(&mut watcher).await, []);
    }

    #[tokio::test]
    async fn an_added_project_reaches_the_clients() {
        let app = App::new("");
        let it = &app.scheduler;
        let mut watcher = it.watch_projects();
        assert_eq!(watcher.next().await.projects.len(), 1);
        let repo = TestRepo::init(app.home.path().join("other"));

        it.add_project(repo.path().into(), None).await.unwrap();

        assert!(watcher.changed.has_changed().unwrap(), "nobody told it");
        assert_eq!(watcher.next().await.projects.len(), 2);
    }
}
