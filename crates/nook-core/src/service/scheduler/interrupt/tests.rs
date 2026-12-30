use nook_protocol::event::{Event, Unused};
use nook_test_support::{TempHome, run_until_stopped, wait_until_exists, write_executable};

use crate::records::task::TaskState;
use crate::service::scheduler::fixture::{App, DO_NOTHING, until};
use crate::system::lock::ProjectLock;

#[tokio::test]
async fn a_person_who_stops_a_task_does_not_wait_for_other_work_in_the_project() {
    // Codex often says nothing, so Nook looks what it changed before it records the end.
    let codex = "kind = \"codex\"\n";
    for (kind, change, is_locked, unused) in [
        ("", "", true, None),
        (codex, "", false, Some(Unused::DidNothing)),
        (codex, "echo x > code", false, None),
        // Nobody could look, so the next agent gets the text again.
        (codex, "echo x > code", true, Some(Unused::DidNothing)),
    ] {
        let home = TempHome::new();
        let (agent, started) = (home.path().join("agent"), home.path().join("started"));
        let runs = run_until_stopped();
        let script = format!("#!/bin/sh\n{change}\ntouch {started:?}\nexec {runs}\n");
        write_executable(&agent, &script);
        let app = App::in_home(
            home,
            &format!(
                "[[agent]]\nname = \"fake\"\n{kind}command = {agent:?}\n\
                 args = [\"exec\", \"{{prompt}}\"]\n"
            ),
        );
        let id = app.request().await;
        until("the agent has started", || started.exists()).await;
        let lock = app.nook.project_lock(&app.project);
        let lock = is_locked.then(|| ProjectLock::acquire(&lock).unwrap());

        let stopped = app.stop(id).await;

        assert_eq!(stopped.state, TaskState::Error, "{}", stopped.reason);
        drop(lock);
        app.until_over(id).await;
        let events = app.open_store().events(id).unwrap();
        let last = events
            .iter()
            .rev()
            .find_map(|recorded| match &recorded.event {
                Event::StateChanged(change) => Some(change),
                _ => None,
            });
        assert_eq!(last.unwrap().unused, unused, "{kind}{change} {is_locked}");
    }
}

#[tokio::test]
async fn what_an_agent_changed_is_found_also_if_something_else_worked_in_the_project() {
    let home = TempHome::new();
    let agent = home.path().join("agent");
    let [started, go, done] = ["started", "go", "done"].map(|name| home.path().join(name));
    let waits = wait_until_exists(&format!("{go:?}"));
    let script =
        format!("#!/bin/sh\necho x > code\ntouch {started:?}\n{waits}\ntouch {done:?}\nexit 1\n");
    write_executable(&agent, &script);
    let app = App::in_home(
        home,
        &format!(
            "[[agent]]\nname = \"fake\"\nkind = \"codex\"\ncommand = {agent:?}\n\
             args = [\"exec\", \"{{prompt}}\"]\n"
        ),
    );
    let id = app.request().await;
    until("the agent has started", || started.exists()).await;
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    std::fs::write(&go, "").unwrap();
    until("the agent has ended", || done.exists()).await;
    drop(lock);

    app.until_over(id).await;

    let events = app.open_store().events(id).unwrap();
    let ends = events.iter().filter_map(|recorded| match &recorded.event {
        Event::StateChanged(change) if change.from == TaskState::Running => Some(change),
        _ => None,
    });
    let ends: Vec<_> = ends.map(|end| (end.to, end.unused)).collect();
    assert_eq!(ends, [(TaskState::Error, None)]);
}

#[tokio::test]
async fn a_task_that_has_just_ended_is_not_stopped_while_its_controls_are_there() {
    let app = App::new(&DO_NOTHING.replacen("\"true\"", "\"false\"", 1));
    let (scheduler, project) = (&app.scheduler, &app.project);
    let store = app.open_store();
    let id = app.request().await;
    app.end(id).await;
    let interruption = app.hang(id);
    let events = store.events(id).unwrap();

    let stopped = scheduler.stop(project, id).await;

    assert_eq!(
        stopped.unwrap_err().to_string(),
        format!("task {id} is error; only a preparing, running, or verifying task can be stopped")
    );
    assert!(!interruption.is_requested());
    assert_eq!(store.events(id).unwrap(), events);
}

/// The start of a run can be a conflict, so the task waits again before that run lets go.
#[tokio::test]
async fn a_waiting_task_is_cancelled_also_while_its_last_run_lets_go() {
    let app = App::new(DO_NOTHING);
    let name = || app.project.clone();
    let stop = app.scheduler.stop_project(name(), None, false);
    stop.await.unwrap();
    let id = app.request().await;
    let interruption = app.hang(id);

    app.scheduler.interrupt(name(), id).await.unwrap();

    let cancelled = app.open_store().task(id).unwrap();
    assert_eq!(cancelled.state, TaskState::Cleaned, "{}", cancelled.reason);
    assert!(!interruption.is_requested());
}
