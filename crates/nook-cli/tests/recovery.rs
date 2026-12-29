//! Tests of what `nook daemon run` does on startup with the tasks that an
//! earlier daemon left active or queued, and what it leaves when it stops.
//! Those of the active tasks protect `docs/resume.md#after-the-daemon-stopped-unexpectedly`.
//!
//! The tests write the tasks into the event store themselves, so that each is in
//! exactly the state the test needs. The crash test runs
//! this very test binary as the daemon that starts an agent and is killed: the
//! `crashing_daemon_fixture` test below starts a daemon, moves a task to
//! Running, starts a fake agent for it, and runs until it is killed.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;

use common::{LONG, project};
use nook_core::daemon::Daemon;
use nook_core::event::{Event, ProcessGroupStarted, StateChanged, TaskCreated};
use nook_core::lock::ProjectLock;
use nook_core::paths::NookDir;
use nook_core::protocol::PROTOCOL_VERSION;
use nook_core::recovery::{REASON, boot_id};
use nook_core::store::EventStore;
use nook_core::task::{StoppedBy, Task, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, end_with_the_parent, git, kill_process_group,
    live_processes_in_group, wait_until, wait_until_exists,
};
use rustix::process::{Pid, Signal, kill_process};

const HOME_VAR: &str = "NOOK_RECOVERY_FIXTURE_HOME";
const AGENT_VAR: &str = "NOOK_RECOVERY_FIXTURE_AGENT";
const FIXTURE: &str = "recovery::crashing_daemon_fixture";

/// Registers a repository under `home` as the project `app`.
fn register_project(home: &TempHome) -> NookDir {
    let repo = TestRepo::init(home.path().join("repo"));
    home.register_project("app", repo.path());
    NookDir::new(home.nook_dir())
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
    let mut daemon = Cleanup::new(home.start_daemon(env!("CARGO_BIN_EXE_nook")));
    let socket = home.nook_dir().join("daemon.sock");
    wait_until(LONG, || {
        home.assert_daemon_runs(&mut daemon.process);
        UnixStream::connect(&socket).map_err(|error| format!("cannot connect: {error}"))
    });
    daemon
}

#[test]
fn only_tasks_left_active_become_error_if_nothing_was_committed() {
    use Trigger::{
        AgentSucceeded, CheckFailed, ChecksPassed, Clean, PreparationFailed, PreparationSucceeded,
        Run, RunAtLimit, SignalsFound,
    };
    let home = TempHome::new();
    let nook = register_project(&home);
    let mut store = EventStore::create(&nook, &project()).expect("the store should open");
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
        create_task(
            &mut store,
            Run,
            &[PreparationSucceeded, AgentSucceeded, SignalsFound],
        ),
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
            TaskState::NeedsReview,
        ]
    );
    drop(store);

    // The repository has no commit and so no default branch. The limit is then
    // unknown, and the queued task stays queued.
    let _daemon = start_daemon(&home);

    let after = EventStore::open(&nook, &project())
        .expect("the store should open")
        .tasks()
        .expect("the tasks should be read");
    let expected: Vec<Task> = before
        .into_iter()
        .zip(&after)
        .map(|(task, found)| match task.state {
            TaskState::Preparing | TaskState::Running | TaskState::Verifying => {
                // The state began when the daemon recorded the error.
                assert!(found.state_since >= task.state_since);
                let reason = if task.state == TaskState::Verifying {
                    format!("{REASON}; task {} has no recorded commit", task.id)
                } else {
                    REASON.to_owned()
                };
                // Only a Running task had an agent, whose failure `[retry]` applies to.
                let failed = task.state == TaskState::Running;
                assert_eq!(found.retries != task.retries, failed, "{:?}", task.state);
                Task {
                    retries: found.retries.clone(),
                    state: TaskState::Error,
                    reason,
                    state_since: found.state_since,
                    state_event: found.state_event,
                    previous_state: Some(task.state),
                    stopped_by: Some(StoppedBy::Daemon),
                    ..task
                }
            }
            _ => task,
        })
        .collect();
    assert_eq!(after, expected);
}

/// When the process `id` started, in the words that `docs/status-json/left-running.md` promises.
fn started(id: u32) -> String {
    if cfg!(target_os = "linux") {
        let stat = std::fs::read_to_string(format!("/proc/{id}/stat")).expect("it runs");
        // The state, which is the third field, follows the name in brackets.
        let (_, after_name) = stat.rsplit_once(')').expect("it has a name");
        let ticks = after_name.split_whitespace().nth(19).expect("the 22nd");
        return format!("{} {ticks}", boot_id().expect("the boot ID should be read"));
    }
    let mut ps = Command::new("/bin/ps");
    ps.args(["-o", "lstart=", "-p", &id.to_string()]);
    let output = ps.env("LC_ALL", "C").env("TZ", "UTC0").output();
    let output = output.expect("ps should run").stdout;
    let words = String::from_utf8(output).expect("ps prints text");
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The daemon side of the crash test. It does nothing unless the real test
/// starts it with `NOOK_RECOVERY_FIXTURE_HOME`, which is why it is ignored.
#[test]
#[ignore = "runs only as the daemon process of `a_killed_daemon_leaves_its_running_task_to_the_next_one`"]
fn crashing_daemon_fixture() {
    let Some(home) = std::env::var_os(HOME_VAR) else {
        return;
    };
    end_with_the_parent();
    let home = PathBuf::from(home);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime should start");
    runtime.block_on(async {
        let nook = NookDir::new(home.join(".nook"));
        let daemon = Daemon::start(&nook).await.expect("the daemon should start");
        let mut store = EventStore::create(&nook, &project()).expect("the store should open");
        let task = create_task(&mut store, Trigger::Run, &[Trigger::PreparationSucceeded]);
        let agent = std::env::var_os(AGENT_VAR).expect("the real test names the agent");
        let mut command = tokio::process::Command::new(agent);
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let pgid = daemon
            .supervisor()
            .spawn(command, None)
            .expect("the agent should start")
            .pgid;
        store
            .record_process_group(
                task.id,
                ProcessGroupStarted {
                    pgid,
                    boot_id: boot_id().expect("the boot ID should be read"),
                    beside: None,
                    leader_started: Some(started(pgid)),
                    beside_started: None,
                    mark: None,
                    beside_mark: None,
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
    let nook = register_project(&home);
    // It ends with the process that wrote it. That is this one, because it has to outlive
    // the fixture.
    let agent = FakeAgent::new()
        .step(Step::RunUntilStopped)
        .write_to(&home.path().join("agent"));
    let mut fixture = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args([
            FIXTURE,
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HOME_VAR, home.path())
        .env(AGENT_VAR, agent.path())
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

/// Commits a `nook.toml` with one slot and `agent`, and leaves `count` queued
/// tasks in the event store.
fn queue_tasks(home: &TempHome, agent: &FakeAgent, count: usize) -> EventStore {
    let nook = register_project(home);
    let script = agent.write_to(home.path());
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    repo.write_nook_toml(&format!(
        "max_parallel = 1\n\
         [[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        script.path().display()
    ));
    repo.commit("initial commit");
    let mut store = EventStore::create(&nook, &project()).expect("the store should open");
    for _ in 0..count {
        store
            .create_task(|id| {
                let branch = format!("nook/{id}");
                let worktree = home.path().join(format!("worktree-{id}"));
                TaskCreated::new(Trigger::RunAtLimit, branch, worktree, "queued".to_owned())
                    .expect("the task can start so")
                    .with_agent("fake".to_owned())
                    .with_prompt("a prompt".to_owned())
            })
            .expect("the task should be created");
    }
    store
}

fn wait_for_states(store: &EventStore, expected: &[TaskState]) {
    wait_until(LONG, || {
        let tasks = store.tasks().expect("the tasks should be read");
        if tasks
            .iter()
            .map(|task| task.state)
            .eq(expected.iter().copied())
        {
            Ok(())
        } else {
            Err(tasks)
        }
    });
}

/// Protects `docs/task-model.md#which-task-is-next`.
#[test]
fn queued_tasks_start_in_request_order_when_the_daemon_starts() {
    let home = TempHome::new();
    let store = queue_tasks(&home, &FakeAgent::new().write("ran", ""), 3);

    let _daemon = start_daemon(&home);
    wait_for_states(&store, &[TaskState::Passed; 3]);

    let mut started = Vec::new();
    for task in store.tasks().expect("the tasks should be read") {
        assert!(
            task.worktree.join("ran").exists(),
            "the agent of task {} should have run: {}",
            task.id,
            task.reason
        );
        for recorded in store.events(task.id).expect("the events should be read") {
            if let Event::StateChanged(change) = recorded.event
                && change.from == TaskState::Queued
            {
                started.push((recorded.seq, task.id.get()));
            }
        }
    }
    started.sort_unstable();
    let order: Vec<u64> = started.into_iter().map(|(_, id)| id).collect();
    assert_eq!(order, [1, 2, 3]);
}

#[test]
fn a_stopping_daemon_ends_the_running_task_and_keeps_the_queue() {
    let home = TempHome::new();
    let agent = FakeAgent::new().step(Step::RunUntilStopped);
    let store = queue_tasks(&home, &agent, 2);
    let mut daemon = start_daemon(&home);
    wait_for_states(&store, &[TaskState::Running, TaskState::Queued]);

    // A client of another version must see that the daemon is not idle.
    let answer = greet(&home, PROTOCOL_VERSION + 1);
    assert!(answer.contains(r#""active_tasks":1"#), "{answer}");

    stop_in_order(&mut daemon);

    wait_for_states(&store, &[TaskState::Error, TaskState::Queued]);
}

/// What the daemon answers to a client of the version `protocol`. It answers nobody before it has
/// started the queued tasks for the first time.
fn greet(home: &TempHome, protocol: u32) -> String {
    let mut client =
        UnixStream::connect(home.nook_dir().join("daemon.sock")).expect("the daemon should accept");
    client
        .set_read_timeout(Some(LONG))
        .expect("the timeout should be set");
    writeln!(client, r#"{{"type":"hello","protocol":{protocol}}}"#).expect("hello should be sent");
    let mut answer = String::new();
    BufReader::new(client)
        .read_line(&mut answer)
        .expect("the daemon should answer");
    answer
}

#[test]
fn queued_tasks_start_once_the_disk_is_back_that_was_away_when_the_daemon_started() {
    let home = TempHome::new();
    drop(queue_tasks(&home, &FakeAgent::new().write("ran", ""), 1));
    let nook = NookDir::new(home.nook_dir());
    let link = nook.root().join("projects/app");
    let disk = home.path().join("disk");
    fs::rename(&link, &disk).expect("the directory should be moved");
    symlink(home.path().join("away"), &link).expect("the link should be made");
    let daemon = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["daemon", "run"])
        .env("NOOK_FOLLOW_EVERY_MS", "50")
        .stdin(Stdio::null())
        .spawn()
        .expect("nook should start");
    let _daemon = Cleanup::new(daemon);
    wait_until(LONG, || {
        UnixStream::connect(nook.root().join("daemon.sock")).map_err(|error| error.to_string())
    });
    greet(&home, PROTOCOL_VERSION);

    fs::rename(&disk, home.path().join("away")).expect("the disk should come back");

    let store = EventStore::create(&nook, &project()).expect("the store should open");
    wait_for_states(&store, &[TaskState::Passed]);
}

/// Stops the daemon like `nook daemon stop`, and waits until it has ended.
fn stop_in_order(daemon: &mut Cleanup) {
    let pid = Pid::from_raw(daemon.process.id().cast_signed()).expect("the pid is valid");
    kill_process(pid, Signal::TERM).expect("SIGTERM should be sent");
    let status = wait_until(LONG, || {
        let status = daemon.process.try_wait().expect("the daemon is a child");
        status.ok_or("the daemon is still running")
    });
    assert!(status.success(), "{status}");
}

#[test]
fn gates_that_a_stopping_daemon_had_no_time_to_judge_do_not_run_again() {
    let home = TempHome::new();
    let store = queue_tasks(&home, &FakeAgent::new().write("ran", ""), 1);
    let id = store.tasks().expect("the tasks should be read")[0].id;
    let (started, go) = (home.path().join("started"), home.path().join("go"));
    let waits = wait_until_exists(&format!("'{}'", go.display()));
    let repo = home.path().join("repo");
    let settings = repo.join("nook.toml");
    let gate = format!("command = '''echo >> '{}'; {waits}'''", started.display());
    let passes = std::fs::read_to_string(&settings).expect("the settings are there");
    let waits = passes.replace("command = \"true\"", &gate);
    std::fs::write(&settings, waits).expect("the settings should be written");
    git(&repo, &["commit", "-q", "-a", "-m", "a gate that waits"]);
    let mut daemon = start_daemon(&home);
    wait_until(LONG, || started.exists().then_some(()).ok_or("no gate"));

    // What the gates changed is compared under it, so the daemon cannot judge them.
    let nook = NookDir::new(home.nook_dir());
    let lock = ProjectLock::acquire(&nook.project_lock(&project())).expect("it should be free");
    std::fs::write(&go, "").expect("the file should be written");
    wait_until(LONG, || {
        let events = store.events(id).expect("the events should be read");
        let mut events = events.iter().map(|recorded| &recorded.event);
        let ended = events.any(|event| matches!(event, Event::CheckResult(_)));
        ended.then_some(()).ok_or("the gate runs")
    });
    stop_in_order(&mut daemon);
    wait_for_states(&store, &[TaskState::Verifying]);
    drop(lock);

    let _daemon = start_daemon(&home);

    let task = store.task(id).expect("the task should be read");
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!(task.reason, "the daemon was stopped");
    let started = std::fs::read_to_string(started).expect("the gate has run");
    assert_eq!(started.lines().count(), 1);
}
