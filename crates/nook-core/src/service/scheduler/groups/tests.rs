use nook_test_support::TestRepo;

use crate::repository::project::protocol::{GroupKey, ProjectList, ToGroup};
use crate::service::scheduler::fixture::App;
use crate::service::scheduler::groups::ProjectsWatcher;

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
