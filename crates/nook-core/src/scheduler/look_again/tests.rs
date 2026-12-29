//! What becomes of a task if the system says only after the start of the daemon what runs of it. The
//! second look is the real one, and the first one got no answer.
//! They protect `docs/resume.md#after-the-daemon-stopped-unexpectedly`.

use std::fs;
use std::time::{Duration, SystemTime};

use nook_test_support::{FakeGitHub, TempHome, system_path, wait_until, wait_until_exists};
use tokio::task::spawn_blocking;

use super::*;
use crate::event::{Event, ProcessGroupStarted};
use crate::recovery::kept::StopOf;
use crate::recovery::{Recovered, recover_without_an_answer};
use crate::scheduler::fixture::{App, DEADLINE, until};
use crate::scheduler::restarted_checks_tests::{
    app_in, kill, kill_during_slow, nook_toml, restart, stop_at_once,
};
use crate::supervisor::Supervisor;

/// A project with one slot, whose agent waits for the file `go` in the home the first time that it runs
/// for a task. Returns it once the daemon was killed while the agent of its task ran.
async fn killed_while_agent_runs() -> (App, TaskId) {
    let home = TempHome::new();
    let [started, go] = ["started", "go"].map(|name| home.path().join(name));
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let started_file = started.display();
    let app = app_in(
        home,
        &format!(
            "max_parallel = 1\n[pull_request]\nauto = false\n[retry]\nmax = 1\nwait = \"1h\"\n\
             [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", '''echo new > added; [ -e '{started_file}' ] && exit 0; \
             touch '{started_file}'; {wait}''', \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
        ),
    );
    // So that a worktree can have settings of its own, as in a project that Nook prepared.
    app.repo
        .git(&["config", "extensions.worktreeConfig", "true"]);
    let id = app.request().await;
    until("the agent runs", || started.exists()).await;
    kill(&app).await;
    (app, id)
}

/// Starts another daemon, to which nobody says what still runs. Returns what looks again.
async fn restart_without_an_answer(app: &mut App) -> impl Future<Output = ()> + Send + use<> {
    let environment = [("PATH", system_path())].into_iter().collect();
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    let Recovered { to_check, unsaid } = recover_without_an_answer(&app.nook).await;
    assert_eq!(to_check, []);
    assert_eq!(unsaid.tasks().count(), 1);
    app.scheduler.look_again(unsaid)
}

fn task(app: &App, id: TaskId) -> Task {
    app.open_store().task(id).unwrap()
}

/// Nobody has to do anything for what was only a slow moment.
#[tokio::test]
async fn a_task_is_retried_by_itself_once_it_is_known_that_nothing_runs() {
    let (mut app, id) = killed_while_agent_runs().await;
    let look = restart_without_an_answer(&mut app).await;

    // It is active like any other task, so it keeps its slot, and a restart waits for it.
    assert_eq!(app.scheduler.active_tasks(), 1);
    let second = app.request().await;
    assert_eq!(task(&app, second).state, TaskState::Queued);
    assert_eq!(task(&app, id).state, TaskState::Running);
    let later = || SystemTime::now() + Duration::from_secs(7200);
    let starts = tokio::spawn(app.scheduler.clone().start_planned_tasks(later));
    tokio::spawn(look);

    let is_retried = || {
        let task = task(&app, id);
        // The other task can have the slot first.
        task.runs == 2 && !task.state.is_active() && task.state != TaskState::Queued
    };
    until("the second run ends", is_retried).await;
    app.until_over(id).await;
    let retried = task(&app, id);
    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
    assert_eq!(app.end(second).await.state, TaskState::Passed);
    let details = app.scheduler.task_details(&app.project, id).await.unwrap();
    let why = "nook retried the task by itself after: daemon stopped unexpectedly";
    assert_eq!(details.began_again, [why]);
    starts.abort();
}

#[tokio::test]
async fn checks_run_again_by_themselves_once_it_is_known_that_nothing_runs() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;
    fs::write(app.home.path().join("go"), "now").unwrap();
    let look = restart_without_an_answer(&mut app).await;
    let began_again = async |app: &App| {
        let details = app.scheduler.task_details(&app.project, id).await;
        details.unwrap().began_again
    };
    assert_eq!(task(&app, id).state, TaskState::Verifying);
    assert_eq!(began_again(&app).await, [""; 0]);

    tokio::spawn(look);

    assert_eq!(app.end(id).await.state, TaskState::Passed);
    let why = "daemon stopped unexpectedly, so the checks run again on the same commit (1 of 3)";
    assert_eq!(began_again(&app).await, [why]);
    // Nothing of the look is left that would count as a task.
    until("nothing is active", || app.scheduler.active_tasks() == 0).await;
}

/// The daemon serves its clients meanwhile, and a person goes on with their work.
#[tokio::test]
async fn a_task_passes_although_a_person_pulled_before_the_next_look() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s") + "[pull_request]\nauto = false\n";
    let github = FakeGitHub::new(home.path());
    let mut app = app_in(home, &toml);
    github.be_origin_of(&app.repo);
    let ssh = app.home.path().join("github/bin/ssh");
    for (name, value) in [
        ("core.sshCommand", ssh.to_str().unwrap()),
        ("ssh.variant", "simple"),
    ] {
        app.repo.git(&["config", name, value]);
    }
    let id = app.request().await;
    kill_during_slow(&app, id).await;
    fs::write(app.home.path().join("go"), "now").unwrap();
    let look = restart_without_an_answer(&mut app).await;
    app.repo.write("new", "theirs\n").commit("what others did");
    let remote = github.repository();
    app.repo
        .git(&["push", "-q", remote.to_str().unwrap(), "main"]);

    tokio::spawn(look);

    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
}

#[tokio::test]
async fn a_task_that_waits_for_the_next_look_can_be_stopped() {
    let (mut app, id) = killed_while_agent_runs().await;
    let look = restart_without_an_answer(&mut app).await;
    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    let stopping = tokio::spawn(async move { scheduler.stop(&project, id).await });
    let store = app.open_store();
    let is_stopped = || store.kept(id).unwrap().stopped == Some(StopOf::User);
    until("the stop is kept", is_stopped).await;
    assert_eq!(task(&app, id).state, TaskState::Running);

    tokio::spawn(look);

    let stopped = stopping.await.unwrap().unwrap();
    assert_eq!(stopped.state, TaskState::Error);
    assert!(stopped.reason.contains("user"), "{}", stopped.reason);
    assert_eq!(stopped.next_start(), None);
    app.until_over(id).await;
    // So a commit that a person makes from now on is known as theirs.
    assert!(app.open_store().history(id).unwrap().left.is_some());
}

/// That is a stop of every task that is active, also of one that waits for the next look.
#[tokio::test]
async fn a_daemon_that_is_stopped_in_order_stops_a_task_that_waits_too() {
    let (mut app, id) = killed_while_agent_runs().await;
    let look = restart_without_an_answer(&mut app).await;

    stop_at_once(&app).await;
    app.scheduler.supervisor().shutdown().await.unwrap();
    look.await;
    assert_eq!(task(&app, id).state, TaskState::Running);
    restart(&mut app).await;

    let stopped = task(&app, id);
    assert_eq!(stopped.state, TaskState::Error);
    assert_eq!(stopped.reason, "the daemon was stopped");
    assert_eq!(stopped.next_start(), None);
}

/// The store says that the checks run again, and they have not started. Whoever stops the task then must
/// not see them run.
#[tokio::test]
async fn checks_do_not_begin_if_the_task_is_stopped_right_before() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;
    let look = restart_without_an_answer(&mut app).await;
    let (locked, is_locked) = oneshot::channel();
    let (scheduler, mut store) = (app.scheduler.clone(), app.open_store());
    let key = (app.project.clone(), id);
    let stops = spawn_blocking(move || {
        let running = scheduler.running();
        locked.send(()).unwrap();
        // The checks need the lock to start.
        wait_until(DEADLINE, || {
            let restarts = store.history(id).unwrap().restarts();
            (restarts == 1).then_some(()).ok_or(restarts)
        });
        let controls = &running.as_ref().unwrap().controls[&key];
        let keep = || store.keep_stop(StopOf::User, |of| of == id);
        assert!(controls.interruption.stop_task(keep));
    });
    is_locked.await.unwrap();

    tokio::spawn(look);
    stops.await.unwrap();

    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Error);
    assert!(ended.reason.contains("user"), "{}", ended.reason);
    let events = app.open_store().events(id).unwrap();
    let results = { events.iter() }.filter(|it| {
        let event = &it.event;
        matches!(event, Event::CheckResult(result) if result.name == "slow")
    });
    assert_eq!(results.count(), 0);
}

/// A person can stop the task before anybody could say it, and maybe nobody ever can. A person has to
/// know of each group what may still run, and the next daemon too. The task has two of them if a gate ran
/// beside its agent.
#[tokio::test]
async fn what_may_still_run_of_a_task_is_recorded_if_nobody_could_say_it() {
    let (mut app, id) = killed_while_agent_runs().await;
    let environment = [("PATH", system_path())].into_iter().collect();
    app.scheduler = Scheduler::new(app.nook.clone(), Arc::new(Supervisor::new()), environment);
    let events = app.open_store().events(id).unwrap();
    let agent = events.into_iter().rev().find_map(|it| match it.event {
        Event::ProcessGroupStarted(started) => Some(started),
        _ => None,
    });
    let agent = agent.unwrap();
    // Nothing gets a signal here, so it does not matter whether a process has this ID.
    let gate = ProcessGroupStarted {
        pgid: 999_999,
        beside: Some(agent.pgid),
        ..agent.clone()
    };
    app.open_store()
        .record_process_group(id, gate.clone())
        .unwrap();
    let recovered = recover_without_an_answer(&app.nook).await;
    let open = recovered.unsaid.into_tasks().remove(0);
    let left = || app.open_store().processes_left().unwrap().remove(&id);
    assert_eq!(left(), None);

    let no_stop = Interruption::default();
    let checks_run = app.scheduler.settle_open(open, &no_stop).await.unwrap();

    assert!(!checks_run);
    let mut pids: Vec<_> = left().unwrap().iter().map(|it| it.pid).collect();
    pids.sort_unstable();
    assert_eq!(pids, [agent.pgid, gate.pgid]);
    assert!(!task(&app, id).state.is_active());
}

/// Also if the answer is there by then: the next daemon does all of it.
#[tokio::test]
async fn a_daemon_that_stops_before_the_next_look_records_nothing() {
    let (mut app, id) = killed_while_agent_runs().await;
    let look = restart_without_an_answer(&mut app).await;
    let before = app.open_store().events(id).unwrap().len();

    kill(&app).await;
    look.await;

    assert_eq!(task(&app, id).state, TaskState::Running);
    assert_eq!(app.open_store().events(id).unwrap().len(), before);
}

#[tokio::test]
async fn a_task_whose_checks_cannot_begin_after_the_next_look_ends_and_says_why() {
    let home = TempHome::new();
    let toml = nook_toml(home.path(), "true", "60s");
    let mut app = app_in(home, &toml);
    let id = app.request().await;
    kill_during_slow(&app, id).await;
    let look = restart_without_an_answer(&mut app).await;
    fs::write(app.home.nook_dir().join("nook.toml"), "[retry").unwrap();

    tokio::spawn(look);

    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Error);
    assert!(ended.reason.contains("nook.toml"), "{}", ended.reason);
}
