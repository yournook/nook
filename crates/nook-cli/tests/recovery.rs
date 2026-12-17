//! Tests of what `nook daemon run` does on startup with the tasks that an
//! earlier daemon left active.
//!
//! No command starts a task yet: that comes with the agent runner (#18) and
//! `nook run` (#24). So the tests write the tasks into the event store
//! themselves, and the crash test runs this very test binary as the daemon
//! that starts an agent and is killed: the `crashing_daemon_fixture` test
//! below starts a daemon, moves a task to Running, starts a sleeping fake
//! agent for it as #18 will, and runs until it is killed.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use nook_core::daemon::Daemon;
use nook_core::event::{ProcessGroupStarted, StateChanged, TaskCreated};
use nook_core::paths::NookDir;
use nook_core::project::{ProjectName, register};
use nook_core::recovery::{REASON, boot_id};
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, kill_process_group, live_processes_in_group, wait_until,
};

const HOME_VAR: &str = "NOOK_RECOVERY_FIXTURE_HOME";
const FIXTURE: &str = "crashing_daemon_fixture";
const LONG: Duration = Duration::from_secs(30);

fn project() -> ProjectName {
    "app".parse().expect("the name is valid")
}

/// Registers a repository under `home` as the project `app`.
fn register_project(home: &Path) -> NookDir {
    let nook = NookDir::new(home.join(".nook"));
    let repo = TestRepo::init(home.join("repo"));
    register(&nook, project(), repo.path()).expect("the project should be registered");
    nook
}

/// Creates a task with `start` and applies `triggers` to it in order.
fn create_task(store: &mut EventStore, start: Trigger, triggers: &[Trigger]) -> Task {
    let mut task = store
        .create_task(|id| {
            TaskCreated::new(
                start,
                format!("nook/{id}"),
                PathBuf::from(format!("/worktrees/app/nook-{id}")),
                format!("started by {start}"),
            )
            .expect("the task can start so")
        })
        .expect("the task should be created");
    for &trigger in triggers {
        let change = StateChanged::new(task.state, trigger, format!("moved by {trigger}"))
            .expect("the transition is in the table");
        task = store
            .change_state(task.id, change)
            .expect("the state should change");
    }
    task
}

/// A process killed when the guard is dropped, so a failing test leaves
/// nothing behind, with the process group of a fake agent it may have left.
struct Cleanup {
    process: Child,
    pgid: Option<u32>,
}

impl Cleanup {
    fn new(process: Child) -> Self {
        Self {
            process,
            pgid: None,
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        // Errors mean the process is already gone.
        let _ = self.process.kill();
        let _ = self.process.wait();
        if let Some(pgid) = self.pgid {
            kill_process_group(pgid);
        }
    }
}

/// Starts `nook daemon run` on `home` and waits until its socket accepts. The
/// daemon binds the socket after recovery, so recovery is over then.
fn start_daemon(home: &TempHome) -> Cleanup {
    let mut daemon = Cleanup::new(
        home.command(env!("CARGO_BIN_EXE_nook"))
            .args(["daemon", "run"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("nook should start"),
    );
    let socket = home.nook_dir().join("daemon.sock");
    wait_until(LONG, || {
        if let Some(status) = daemon
            .process
            .try_wait()
            .expect("the daemon should be waited for")
        {
            return Err(format!("the daemon exited early with {status}"));
        }
        UnixStream::connect(&socket).map_err(|error| format!("cannot connect: {error}"))
    });
    daemon
}

#[test]
fn only_tasks_left_preparing_running_or_verifying_become_error() {
    use Trigger::{
        AgentSucceeded, CheckFailed, ChecksPassed, Clean, PreparationFailed, PreparationSucceeded,
        Run, RunAtLimit,
    };
    let home = TempHome::new();
    let nook = register_project(home.path());
    let mut store = EventStore::open(&nook, &project()).expect("the store should open");
    let before = [
        create_task(&mut store, RunAtLimit, &[]),
        create_task(&mut store, Run, &[]),
        create_task(&mut store, Run, &[PreparationSucceeded]),
        create_task(&mut store, Run, &[PreparationSucceeded, AgentSucceeded]),
        create_task(
            &mut store,
            Run,
            &[PreparationSucceeded, AgentSucceeded, ChecksPassed],
        ),
        create_task(
            &mut store,
            Run,
            &[PreparationSucceeded, AgentSucceeded, CheckFailed],
        ),
        create_task(&mut store, Run, &[PreparationFailed]),
        create_task(&mut store, Run, &[PreparationFailed, Clean]),
    ];
    let states: Vec<TaskState> = before.iter().map(|task| task.state).collect();
    assert_eq!(
        states,
        [
            TaskState::Queued,
            TaskState::Preparing,
            TaskState::Running,
            TaskState::Verifying,
            TaskState::Passed,
            TaskState::Failed,
            TaskState::Error,
            TaskState::Cleaned,
        ]
    );
    drop(store);

    let _daemon = start_daemon(&home);

    let after = EventStore::open(&nook, &project())
        .expect("the store should open")
        .tasks()
        .expect("the tasks should be read");
    let expected: Vec<Task> = before
        .into_iter()
        .map(|task| match task.state {
            TaskState::Preparing | TaskState::Running | TaskState::Verifying => Task {
                state: TaskState::Error,
                reason: REASON.to_owned(),
                ..task
            },
            _ => task,
        })
        .collect();
    assert_eq!(after, expected);
}

/// The daemon side of the crash test. It does nothing unless the real test
/// starts it with `NOOK_RECOVERY_FIXTURE_HOME`, which is why it is ignored.
#[test]
#[ignore = "runs only as the daemon process of `a_killed_daemon_leaves_its_running_task_to_the_next_one`"]
fn crashing_daemon_fixture() {
    let Some(home) = std::env::var_os(HOME_VAR) else {
        return;
    };
    let home = PathBuf::from(home);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime should start");
    runtime.block_on(async {
        let nook = NookDir::new(home.join(".nook"));
        let daemon = Daemon::start(&nook).await.expect("the daemon should start");
        let mut store = EventStore::open(&nook, &project()).expect("the store should open");
        let task = create_task(&mut store, Trigger::Run, &[Trigger::PreparationSucceeded]);
        let agent = FakeAgent::new()
            .step(Step::Sleep(Duration::from_secs(600)))
            .write_to(&home.join("agent"));
        let mut command = tokio::process::Command::new(agent.path());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let pgid = daemon
            .supervisor()
            .spawn(command)
            .expect("the agent should start")
            .pgid;
        store
            .record_process_group(
                task.id,
                ProcessGroupStarted {
                    pgid,
                    boot_id: boot_id().expect("the boot ID should be read"),
                },
            )
            .expect("the group should be recorded");
        let mut stdout = std::io::stdout();
        writeln!(stdout, "pgid {pgid}").expect("stdout should be written");
        stdout.flush().expect("stdout should be flushed");
        daemon.run().await.expect("the daemon should shut down");
    });
}

#[test]
fn a_killed_daemon_leaves_its_running_task_to_the_next_one() {
    let home = TempHome::new();
    let nook = register_project(home.path());
    let mut fixture = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args([
            FIXTURE,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HOME_VAR, home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the fixture should start");
    let stdout = fixture.stdout.take().expect("stdout is piped");
    let mut cleanup = Cleanup::new(fixture);

    // Read the group ID on a thread, so a fixture that hangs before printing
    // fails the test after a deadline instead of blocking it.
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            // libtest prints "test <name> ... " before the test's own output.
            if let Some((_, pgid)) = line.split_once("pgid ") {
                let _ = sender.send(pgid.parse::<u32>().expect("the group ID is a number"));
            }
        }
    });
    let pgid = receiver
        .recv_timeout(LONG)
        .expect("the fixture should print the group ID");
    cleanup.pgid = Some(pgid);
    let store = EventStore::open(&nook, &project()).expect("the store should open");
    let running = store.tasks().expect("the tasks should be read");
    assert_eq!(
        running.iter().map(|task| task.state).collect::<Vec<_>>(),
        [TaskState::Running]
    );

    cleanup.process.kill().expect("SIGKILL should be sent");
    cleanup
        .process
        .wait()
        .expect("the fixture should be reaped");
    assert_ne!(
        live_processes_in_group(pgid),
        Vec::<u32>::new(),
        "the agent should outlive the killed daemon"
    );

    let _daemon = start_daemon(&home);

    let tasks = store.tasks().expect("the tasks should be read");
    assert_eq!(
        tasks
            .iter()
            .map(|task| (task.id, task.state, task.reason.as_str()))
            .collect::<Vec<_>>(),
        [(running[0].id, TaskState::Error, REASON)]
    );
    assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
}
