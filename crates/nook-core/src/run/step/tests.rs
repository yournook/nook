use std::future::pending;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nook_protocol::event::{Event, ProcessGroupStarted};
use nook_test_support::{
    TempHome, live_processes_in_group, run_until_stopped, wait_until, wait_until_exists, waiter,
    write_executable,
};
use tokio::process::Command;
use tokio::sync::oneshot;

use super::{End, Ended, StepCommand, run};
use crate::Error;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskId;
use crate::system::error::describe;
use crate::system::supervisor::{Role, Supervisor};

const LONG: Duration = Duration::from_secs(60);

struct Ran {
    ended: Result<Ended, Error>,
    has_run: bool,
    told: Option<u32>,
    recorded: Vec<ProcessGroupStarted>,
    agents: Vec<u32>,
}

impl Ran {
    async fn new(
        supervisor: &Supervisor,
        has_task: bool,
        cancel: impl Future<Output = ()>,
    ) -> Self {
        Self::of("touch", true, supervisor, has_task, cancel).await
    }

    async fn of(
        program: &str,
        is_agent: bool,
        supervisor: &Supervisor,
        has_task: bool,
        cancel: impl Future<Output = ()>,
    ) -> Self {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap().id;
        let mut touch = Command::new(program);
        touch.arg("ran").current_dir(home.path()).env_clear();
        touch.env("PATH", "/usr/bin:/bin");
        let output = [Stdio::null(), Stdio::null()];
        let mut command = StepCommand::without_logs("test", touch, output);
        let (tell, told) = oneshot::channel();
        (command.started, command.agent) = (Some(tell), is_agent.then_some(Role::Task));
        let id = if has_task {
            task
        } else {
            TaskId::new(99).unwrap()
        };

        let ended = run(supervisor, &mut store, id, command, LONG, cancel).await;

        let (mut recorded, mut agents) = (Vec::new(), Vec::new());
        for it in store.events(task).unwrap() {
            match it.event {
                Event::ProcessGroupStarted(group) => recorded.push(group),
                Event::AgentStarted(agent) => agents.push(agent.pgid),
                _ => {}
            }
        }
        for group in &recorded {
            assert_eq!(live_processes_in_group(group.pgid), Vec::<u32>::new());
        }
        Self {
            ended,
            has_run: home.path().join("ran").exists(),
            told: told.await.ok(),
            recorded,
            agents,
        }
    }

    #[track_caller]
    fn assert_not_run(&self) {
        assert!(!self.has_run);
        assert_eq!(self.told, None);
        assert_eq!(self.agents, Vec::<u32>::new());
    }
}

fn with_nook(home: &Path, script: &str) -> Supervisor {
    let nook = home.join("nook");
    write_executable(&nook, &format!("#!/bin/sh\n{script}\n"));
    Supervisor::with_program(nook)
}

#[tokio::test]
async fn a_step_runs_once_its_group_is_recorded_and_others_hear_of_it() {
    let ran = Ran::new(&Supervisor::new(), true, pending()).await;

    assert!(ran.has_run);
    let end = ran.ended.unwrap().end.unwrap();
    assert!(matches!(end, End::Exited(status) if status.success()));
    let [group] = &ran.recorded[..] else {
        panic!("{:?}", ran.recorded);
    };
    assert_eq!(ran.told, Some(group.pgid));
    assert!(group.leader_started.is_some());
    assert!(group.mark.is_some());
}

/// Only what an agent was told can be delivered.
#[tokio::test]
async fn it_is_recorded_that_an_agent_runs_but_not_that_another_step_does() {
    for is_agent in [true, false] {
        let ran = Ran::of("touch", is_agent, &Supervisor::new(), true, pending()).await;

        assert!(ran.has_run);
        let groups = ran.recorded.iter().map(|group| group.pgid);
        let expected: Vec<u32> = groups.filter(|_| is_agent).collect();
        assert_eq!(ran.agents, expected, "{is_agent}");
    }
}

#[tokio::test]
async fn that_an_agent_ran_is_recorded_at_its_end_if_the_store_failed_before() {
    let (fixture, home) = (Fixture::new(), TempHome::new());
    let (mut store, other) = (fixture.open(), fixture.open());
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events WHEN NEW.kind = 'agent_started'
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    other.conn().execute_batch(refuses).unwrap();
    let mut waits = Command::new("sh");
    waits.args(["-c", &wait_until_exists("go")]);
    waits.current_dir(home.path()).env_clear();
    waits.env("PATH", "/usr/bin:/bin");
    let output = [Stdio::null(), Stdio::null()];
    let mut command = StepCommand::without_logs("test", waits, output);
    let (tell, told) = oneshot::channel();
    (command.started, command.agent) = (Some(tell), Some(Role::Task));
    let supervisor = Supervisor::new();
    let runs = run(&supervisor, &mut store, id, command, LONG, pending());
    let works_again = async {
        told.await.unwrap();
        let works = other.conn().execute_batch("DROP TRIGGER refusal");
        works.unwrap();
        std::fs::write(home.path().join("go"), "").unwrap();
    };

    let (ended, ()) = tokio::join!(runs, works_again);

    ended.unwrap();
    let events = store.events(id).unwrap().into_iter();
    let started = events.filter(|it| matches!(it.event, Event::AgentStarted(_)));
    assert_eq!(started.count(), 1);
}

#[tokio::test]
async fn a_step_whose_group_cannot_be_recorded_never_runs() {
    let ran = Ran::new(&Supervisor::new(), false, pending()).await;

    ran.assert_not_run();
    assert_eq!(ran.recorded, []);
    let error = describe(&ran.ended.unwrap_err());
    assert!(error.contains("99"), "{error}");
}

/// As when somebody stops the task while the group is being recorded. The process ignores SIGTERM.
#[tokio::test]
async fn a_step_that_is_over_before_it_is_let_go_never_runs() {
    let home = TempHome::new();
    let is_deaf = home.path().join("is-deaf");
    let script = format!(
        "trap '' TERM; touch '{}'; exec '{}' \"$@\"",
        is_deaf.display(),
        waiter().display()
    );
    let cancel = async {
        // Blocks, so that it completes when it is first polled.
        wait_until(LONG, || is_deaf.exists().then_some(()).ok_or("not yet"));
    };
    let ran = Ran::new(&with_nook(home.path(), &script), true, cancel).await;

    ran.assert_not_run();
    let ended = ran.ended.unwrap();
    assert!(matches!(ended.end, Ok(End::Interrupted)));
    ended.stopped.unwrap();
    assert_eq!(ran.recorded.len(), 1);
}

#[tokio::test]
async fn a_step_that_cannot_start_is_an_error_and_nobody_hears_of_its_group() {
    let supervisor = Supervisor::new();
    let ran = Ran::of("no-such-program", true, &supervisor, true, pending()).await;

    ran.assert_not_run();
    let error = describe(&ran.ended.unwrap_err());
    let start = "could not start \"no-such-program\": ";
    assert!(error.starts_with(start), "{error}");
}

#[tokio::test]
async fn a_nook_that_does_not_start_the_command_is_an_error_and_no_result() {
    let home = TempHome::new();
    let ran = Ran::new(&with_nook(home.path(), "exit 0"), true, pending()).await;

    ran.assert_not_run();
    let error = describe(&ran.ended.unwrap_err());
    assert!(error.contains("was nook replaced"), "{error}");
}

/// As when the system is short of memory.
#[tokio::test]
async fn a_step_that_is_killed_while_it_waits_is_an_error_and_no_result() {
    let home = TempHome::new();
    let supervisor = with_nook(home.path(), "kill -KILL $$");
    let ran = Ran::new(&supervisor, true, pending()).await;

    ran.assert_not_run();
    let error = describe(&ran.ended.unwrap_err());
    let says = "could not start \"touch\": the nook that starts it was killed by signal 9";
    assert_eq!(error, says);
}

#[tokio::test]
async fn a_step_that_a_shutdown_ends_while_it_waits_says_that_the_daemon_stops() {
    let home = TempHome::new();
    let supervisor = with_nook(home.path(), &format!("exec {}", run_until_stopped()));
    let (is_let_go, let_go) = oneshot::channel();
    let cancel = async {
        is_let_go.send(()).unwrap();
        pending::<()>().await;
    };
    let shutdown = async {
        let_go.await.unwrap();
        supervisor.shutdown().await.unwrap();
    };
    let (ran, ()) = tokio::join!(Ran::new(&supervisor, true, cancel), shutdown);

    ran.assert_not_run();
    let error = describe(&ran.ended.unwrap_err());
    assert_eq!(error, describe(&Error::daemon_stopping()));
}
