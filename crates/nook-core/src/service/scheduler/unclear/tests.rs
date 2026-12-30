//! That each round leaves such a project alone is tested where the round is.

use std::fs;
use std::os::unix::fs::symlink;

use tokio::runtime::Builder;

use super::super::fixture::{App, DO_NOTHING, leaves_alone, while_disk_is_away};
use crate::repository::project::Registry;
use crate::system::error::describe;
use crate::system::logging::logged;

#[test]
fn a_project_is_said_to_be_unclear_once_until_that_changes() {
    let app = App::new(DO_NOTHING);
    let look = || app.scheduler.look_for_database(&app.project);
    assert_eq!(look(), Some(false));
    drop(app.open_store());
    assert_eq!(look(), Some(true));

    leaves_alone(&app.nook, &app.project, || {
        look();
    });
    while_disk_is_away(&app.nook, &app.project, || assert_eq!(look(), None));
    assert_eq!(look(), Some(true));

    // The second time it is the same reason as before, but it was over in between.
    let [link, aside] = [
        app.nook.project_dir(&app.project),
        app.nook.root().join("aside"),
    ];
    fs::rename(&link, &aside).unwrap();
    for _ in 0..2 {
        symlink(app.nook.root().join("gone"), &link).unwrap();
        let (found, log) = logged(|| [look(), look()]);
        assert_eq!(found, [None, None]);
        assert_eq!(log.lines().count(), 1, "{log}");
        fs::remove_file(&link).unwrap();
        assert_eq!(look(), Some(false));
    }
}

/// Deleting the link is also the way to remove a project whose disk is gone for good.
#[test]
fn what_a_person_asks_for_says_what_to_do_and_changes_nothing() {
    let app = App::new(DO_NOTHING);
    drop(app.open_store());
    let registry = || fs::read(app.nook.projects_file()).unwrap();
    let before = registry();
    let (scheduler, project) = (&app.scheduler, &app.project);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();

    while_disk_is_away(&app.nook, project, || {
        let errors = runtime.block_on(async {
            let project = || project.clone();
            [
                scheduler.request(app.new_task()).await.unwrap_err(),
                { scheduler.stop_project(project(), None, true).await }.unwrap_err(),
                scheduler.start_project(project()).await.unwrap_err(),
                scheduler.sync_issues(project()).await.unwrap_err(),
                scheduler.tasks(&project()).await.unwrap_err(),
                scheduler.remove_project(project()).await.unwrap_err(),
            ]
        });
        for error in errors {
            let error = describe(&error);
            assert!(error.contains("nobody can tell whether"), "{error}");
            assert!(error.contains("or delete the link"), "{error}");
        }
        assert_eq!(registry(), before);
    });

    let link = app.nook.project_dir(project);
    fs::remove_dir_all(&link).unwrap();
    symlink(app.nook.root().join("gone"), &link).unwrap();
    let remove = || runtime.block_on(scheduler.remove_project(project.clone()));
    remove().unwrap_err();
    fs::remove_file(&link).unwrap();
    remove().unwrap();
    let registered = Registry::load(&app.nook).unwrap();
    registered.find_by_name(project).unwrap_err();
}

#[tokio::test]
async fn a_project_without_a_task_gets_a_database_only_to_keep_that_it_is_stopped() {
    let app = App::new(DO_NOTHING);
    let (scheduler, project) = (&app.scheduler, &app.project);
    let database = app.nook.database(project);

    assert_eq!(scheduler.tasks(project).await.unwrap(), []);
    scheduler.start_project(project.clone()).await.unwrap();
    assert!(!database.exists());

    let stop = scheduler.stop_project(project.clone(), None, false).await;
    stop.unwrap();
    assert!(app.open_store().stop().unwrap().is_some());
    scheduler.start_project(project.clone()).await.unwrap();
    assert_eq!(app.open_store().stop().unwrap(), None);
}
