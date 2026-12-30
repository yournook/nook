//! Tasks that somebody stopped, and whose daemon was gone before they had ended. The next one
//! must not let them go on by itself.

use std::fs;
use std::path::PathBuf;

use nook_protocol::event::{Event, RecordedEvent};
use nook_test_support::{TempHome, TestRepo, wait_until_exists};

use super::fixture::{App, until};
use super::restarted_checks_tests::{app_in, kill, restart, stop_at_once};
use crate::records::store::fixture::created;
use crate::records::store::kept::StopOf;
use crate::records::task::{TaskId, TaskState};
use crate::system::lock::ProjectLock;

/// Each in another state of the task.
const STEPS: [&str; 3] = ["setup", "agent", "gate"];

const BY_USER: &str = "the task was interrupted by the user";

/// The steps that have started, in order.
fn started(app: &App) -> Vec<String> {
    let started = fs::read_to_string(app.home.path().join("started")).unwrap_or_default();
    started.lines().map(str::to_owned).collect()
}

/// A project that retries a failed agent, and a task of it that is at `step`. Each step says that it
/// has started, and waits for the file with its name in the home. The gate fails if the file `fails`
/// is there.
async fn app_at(step: &str) -> (App, TaskId) {
    let home = TempHome::new();
    let at = |name: &str| format!("'{}'", home.path().join(name).display());
    let [setup, agent, gate] = STEPS.map(|name| {
        let waits = wait_until_exists(&at(name));
        format!("echo {name} >> {}; {waits}", at("started"))
    });
    let gate = format!("{gate}; [ ! -e {} ]", at("fails"));
    let toml = format!(
        "[retry]\nmax = 2\nwait = \"1h\"\n\
         [worktree]\nsetup = '''{setup}'''\n\
         [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", '''echo new > added; {agent}''', \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = '''{gate}'''\n"
    );
    for before in STEPS.iter().take_while(|name| **name != step) {
        fs::write(home.path().join(before), "").unwrap();
    }
    let app = app_in(home, &toml);
    let id = app.request().await;
    let is_there = || started(&app).last().is_some_and(|last| last == step);
    until("the step starts", is_there).await;
    (app, id)
}

/// Lets another daemon find the task, which is still active, and checks that it only says `why`
/// the task has ended.
async fn nothing_goes_on(app: &mut App, id: TaskId, why: &str) {
    let task = |app: &App| app.open_store().task(id).unwrap();
    assert!(task(app).state.is_active());
    let before = started(app);

    restart(app).await;

    let ended = task(app);
    assert_eq!((ended.state, &*ended.reason), (TaskState::Error, why));
    assert_eq!(ended.next_start(), None);
    assert_eq!(started(app), before);
}

#[tokio::test]
async fn nothing_goes_on_by_itself_after_the_daemon_was_stopped_in_order() {
    for step in STEPS {
        let (mut app, id) = app_at(step).await;

        stop_at_once(&app).await;
        app.scheduler.supervisor().shutdown().await.unwrap();

        nothing_goes_on(&mut app, id, "the daemon was stopped").await;
    }
}

#[tokio::test]
async fn a_daemon_that_stops_in_order_keeps_that_also_for_a_task_that_only_the_store_has() {
    let app = App::new("");
    // Such as one whose end could not be recorded.
    let task = app.open_store().create_task(|_| created("nook/1")).unwrap();
    stop_at_once(&app).await;
    let kept = app.open_store().kept(task.id).unwrap();
    assert_eq!(kept.stopped, Some(StopOf::Daemon));
}

/// Another program can hold the lock of a database, such as one that makes a backup.
#[tokio::test]
async fn a_locked_database_does_not_keep_the_daemon_from_the_other_projects() {
    let app = App::new("");
    let other = TestRepo::init(app.home.path().join("other"));
    app.home.register_project("other", other.path());
    let stores = [app.project.clone(), "other".parse().unwrap()].map(|project| {
        let mut store = app.scheduler.0.stores.create(&project).unwrap();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        (store, id)
    });
    for [locked, free] in [[0, 1], [1, 0]] {
        let (free, id) = &stores[free];
        let conn = stores[locked].0.conn();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let is_kept = || free.kept(*id).unwrap().stopped == Some(StopOf::Daemon);
        let kept = async {
            until("the stop is kept for the other project", is_kept).await;
            conn.execute_batch("ROLLBACK").unwrap();
        };
        tokio::join!(app.scheduler.keep_that_the_daemon_stops(), kept);

        free.conn().execute_batch("DELETE FROM refs_read").unwrap();
    }
}

#[tokio::test]
async fn a_task_that_the_user_stopped_does_not_go_on_if_the_daemon_is_killed_before_it_ended() {
    for step in STEPS {
        let (mut app, id) = app_at(step).await;

        // Nothing else runs on this thread until the tasks are gone, so none of them hears of it.
        let project = app.project.clone();
        app.scheduler.interrupt_active(project, id).unwrap();
        kill(&app).await;

        nothing_goes_on(&mut app, id, BY_USER).await;
    }
}

#[tokio::test]
async fn each_way_to_stop_a_task_is_kept_before_the_task_has_ended() {
    for whole_project in [true, false] {
        for step in ["agent", "gate"] {
            let (mut app, id) = app_at(step).await;
            // What changed is compared under it, so the run gets no further than that.
            let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
            let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
            let stopping = tokio::spawn(async move {
                if whole_project {
                    let stopped = scheduler.stop_project(project, None, true).await;
                    stopped.map(|_| ())
                } else {
                    scheduler.interrupt(project, id).await
                }
            });
            let key = (app.project.clone(), id);
            let is_told = || {
                let running = app.scheduler.running();
                let controls = &running.as_ref().unwrap().controls[&key];
                controls.interruption.is_requested()
            };
            until("the task is told", is_told).await;
            let kept = app.open_store().kept(id).unwrap().stopped;
            kill(&app).await;
            // Whoever asked waits on a thread of its own, which a killed daemon does not leave.
            app.scheduler.0.ended.send_replace(());
            let _ = stopping.await.unwrap();
            drop(lock);
            assert_eq!(kept, Some(StopOf::User), "{step} {whole_project}");

            restart(&mut app).await;

            let ended = app.open_store().task(id).unwrap();
            assert_eq!(ended.state, TaskState::Error);
            let says = "interrupted by the user";
            assert!(ended.reason.ends_with(says), "{}", ended.reason);
            assert_eq!(ended.next_start(), None);
        }
    }
}

#[tokio::test]
async fn a_task_is_stopped_also_if_that_cannot_be_kept() {
    for step in ["agent", "gate"] {
        let (app, id) = app_at(step).await;
        let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
        app.open_store().conn().execute_batch(refuses).unwrap();

        let stopped = app.scheduler.stop(&app.project, id).await.unwrap();

        assert_eq!(stopped.state, TaskState::Error);
        let says = "interrupted by the user";
        assert!(stopped.reason.ends_with(says), "{}", stopped.reason);
    }
}

/// What changed is compared after the last check, and nothing asks for a stop anymore then.
#[tokio::test]
async fn a_task_whose_checks_fail_while_the_user_stops_it_is_not_retried() {
    for stops in [false, true] {
        let (app, id) = app_at("gate").await;
        // The settings are compared under it, so the run gets no further than that.
        let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
        for file in ["fails", "gate"] {
            fs::write(app.home.path().join(file), "").unwrap();
        }
        let store = app.open_store();
        let is_result = |it: &RecordedEvent| matches!(it.event, Event::CheckResult(_));
        let has_failed = || store.events(id).unwrap().iter().any(is_result);
        until("the check has failed", has_failed).await;
        if stops {
            let project = app.project.clone();
            app.scheduler.interrupt_active(project, id).unwrap();
        }
        drop(lock);

        let failed = app.end(id).await;

        assert_eq!(failed.state, TaskState::Failed, "{}", failed.reason);
        assert_eq!(failed.next_start().is_none(), stops, "{}", failed.reason);
        let says = failed.reason.ends_with("; the user stopped the task");
        assert_eq!(says, stops, "{}", failed.reason);
    }
}

#[tokio::test]
async fn a_setting_that_changed_before_the_user_stopped_the_agent_is_found() {
    let (app, id) = app_at("agent").await;
    app.repo.git(&["config", "core.hooksPath", "hooks"]);

    let stopped = app.scheduler.stop(&app.project, id).await.unwrap();
    app.until_over(id).await;

    assert_eq!(stopped.reason, "the agent was interrupted by the user");
    let run = app.open_store().history(id).unwrap().runs.pop().unwrap();
    let found = run.ref_changes.iter().flat_map(|found| &found.changes);
    let names: Vec<_> = found.map(|change| change.name.as_str()).collect();
    assert_eq!(names, ["config core.hookspath"]);
}

/// A task whose gate failed, and whose setup has to run again before its checks do. It changes a Git
/// setting then, after which it does `then`. The file `again` in the home says that it has begun.
async fn sets_up_again(then: &str) -> (App, TaskId) {
    let home = TempHome::new();
    let at = |name: &str| format!("'{}'", home.path().join(name).display());
    let (first, again) = (at("first"), at("again"));
    let toml = format!(
        "[worktree]\nsetup = '''[ -e {first} ] || {{ echo > {first}; exit 0; }}; {then}'''\n\
         [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", \"echo new > added\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"false\"\n"
    );
    let app = app_in(home, &toml.replace("AGAIN", &again));
    let id = app.request().await;
    assert_eq!(app.end(id).await.state, TaskState::Failed);
    let note: PathBuf = app.nook.setup_again(&app.project, id);
    fs::write(note, "target").unwrap();
    (app, id)
}

const SETS: &str = "git config core.hooksPath hooks";

#[tokio::test]
async fn a_setting_that_a_repeated_setup_changes_before_the_checks_is_found() {
    let changed = "refs or Git settings outside the task branch changed while the task ran: ";
    for (then, says) in [(SETS.to_owned(), changed), (format!("{SETS}; exit 3"), "")] {
        let (app, id) = sets_up_again(&then).await;
        let recheck = app.scheduler.recheck(app.project.clone(), id, Vec::new());
        recheck.await.unwrap();

        let ended = app.end(id).await;

        assert_eq!(ended.state, TaskState::Error, "{then}");
        assert!(ended.reason.starts_with(says), "{}", ended.reason);
        assert_eq!(ended.reason.starts_with(changed), !says.is_empty());
        let run = app.open_store().history(id).unwrap().runs.pop().unwrap();
        let found = run.ref_changes.iter().flat_map(|found| &found.changes);
        let names: Vec<_> = found.map(|change| change.name.as_str()).collect();
        assert_eq!(names, ["config core.hookspath"], "{then}");
    }
}

#[tokio::test]
async fn what_a_person_changes_after_a_repeated_setup_is_not_from_the_task() {
    let waits = |go: &str| format!("echo > AGAIN; {}", wait_until_exists(go));
    let (mut app, id) = sets_up_again(&waits("go")).await;
    let store = app.open_store();
    let recheck = app.scheduler.recheck(app.project.clone(), id, Vec::new());
    let task = recheck.await.unwrap();
    let again = app.home.path().join("again");
    until("the setup runs again", || again.exists()).await;
    assert!(store.kept(id).unwrap().read.is_some());
    let stop = app.scheduler.stop_project(app.project.clone(), None, false);
    stop.await.unwrap();
    fs::write(task.worktree.join("go"), "").unwrap();
    let is_compared = || store.kept(id).unwrap().read.is_none();
    until("the settings are compared", is_compared).await;

    app.repo.git(&["config", "core.hooksPath", "hooks"]);
    kill(&app).await;
    restart(&mut app).await;

    assert_eq!(store.task(id).unwrap().state, TaskState::Verifying);
    let run = store.history(id).unwrap().runs.pop().unwrap();
    let changes = run.ref_changes.iter().flat_map(|found| &found.changes);
    assert_eq!(changes.count(), 0);
}
