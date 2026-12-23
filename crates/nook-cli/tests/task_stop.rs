//! Tests of `nook task stop`, through the binary and the daemon.

mod common;

use std::path::PathBuf;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, live_processes_in_group, stderr_of, stdout_of, wait_until,
};

const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// An agent, or a setup or check command, that creates `ready` in the worktree
/// and then waits with a background process until both are stopped.
fn waiting() -> FakeAgent {
    let never = || Step::WaitForFile(PathBuf::from("never"));
    FakeAgent::new()
        .step(Step::Background(vec![never()]))
        .write("ready", "")
        .step(never())
}

/// The registered project `app` with one slot.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `config` continues the `[[agent]]` entry of `nook.toml`. `{waiting}` in it
    /// is the path of a [`waiting`] script.
    fn new(agent: &FakeAgent, config: &str) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let waiting = waiting().write_to(&home.path().join("waiting"));
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n{}",
            agent.path().display(),
            config.replace("{waiting}", &waiting.path().to_string_lossy())
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self
            .home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .output()
            .expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    fn store(&self) -> EventStore {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    fn task(&self, id: u64) -> Task {
        self.store()
            .task(task_id(id))
            .expect("the task should be read")
    }

    fn events(&self, id: u64) -> Vec<Event> {
        let events = self.store().events(task_id(id));
        events
            .expect("the events should be read")
            .into_iter()
            .map(|recorded| recorded.event)
            .collect()
    }

    /// Waits until a [`waiting`] script runs for task `id`, which must then be
    /// in `state`.
    #[track_caller]
    fn wait_until_ready(&self, id: u64, state: TaskState) {
        let ready = self
            .home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}/ready"));
        wait_until(LONG, || {
            ready.exists().then_some(()).ok_or_else(|| self.events(id))
        });
        assert_eq!(self.task(id).state, state);
    }

    /// Asserts that task `id` started a process and that none of them is left.
    #[track_caller]
    fn assert_no_process_left(&self, id: u64) {
        let groups: Vec<u32> = self
            .events(id)
            .into_iter()
            .filter_map(|event| match event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .collect();
        assert!(!groups.is_empty(), "no process was started");
        for pgid in groups {
            assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        }
    }
}

fn project() -> ProjectName {
    "app".parse().expect("the name is valid")
}

fn task_id(id: u64) -> TaskId {
    TaskId::new(id).expect("the ID is valid")
}

/// Stops a task while a [`waiting`] script runs in `state`.
#[track_caller]
fn assert_stopped(agent: &FakeAgent, config: &str, state: TaskState, reason: &str) {
    let fixture = Fixture::new(agent, config);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(1, state);

    let output = fixture.nook(&["task", "stop", "1"], 0);

    // Read at once: the command returns only when the task has ended.
    let task = fixture.task(1);
    assert_eq!(
        (task.state, task.reason.as_str()),
        (TaskState::Error, reason)
    );
    fixture.assert_no_process_left(1);
    assert_eq!(stdout_of(&output), format!("stopped task 1: {reason}\n"));
}

#[test]
fn a_task_is_stopped_during_setup() {
    assert_stopped(
        &FakeAgent::new(),
        &format!("[worktree]\nsetup = \"{{waiting}}\"\n{PASSING}"),
        TaskState::Preparing,
        "setup was interrupted by the user",
    );
}

#[test]
fn a_task_is_stopped_while_the_agent_runs() {
    assert_stopped(
        &waiting(),
        PASSING,
        TaskState::Running,
        "the agent was interrupted by the user",
    );
}

#[test]
fn a_task_is_stopped_during_a_gate_that_can_fail_it() {
    assert_stopped(
        &FakeAgent::new(),
        "[[gate]]\nname = \"test\"\ncommand = \"{waiting}\"\non_fail = \"fail\"\n",
        TaskState::Verifying,
        "the check \"test\" was interrupted by the user",
    );
}

#[test]
fn a_task_is_stopped_during_a_gate_that_asks_for_review() {
    let gate = "[[gate]]\nname = \"mutants\"\ncommand = \"{waiting}\"\non_fail = \"review\"\n";
    assert_stopped(
        &FakeAgent::new(),
        &format!("{PASSING}{gate}"),
        TaskState::Verifying,
        "the check \"mutants\" was interrupted by the user",
    );
}

#[test]
fn an_agent_that_ignores_sigterm_is_stopped_with_its_background_process() {
    let never = || Step::WaitForFile(PathBuf::from("never"));
    let agent = FakeAgent::new()
        .step(Step::IgnoreSigterm)
        .step(Step::Background(vec![never()]))
        .write("ready", "")
        .step(never());
    assert_stopped(
        &agent,
        PASSING,
        TaskState::Running,
        "the agent was interrupted by the user",
    );
}

#[test]
fn a_queued_task_is_refused_and_starts_when_the_running_one_is_stopped() {
    let fixture = Fixture::new(&waiting(), PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(1, TaskState::Running);
    let before = fixture.events(2);

    let output = fixture.nook(&["task", "stop", "2"], 1);

    let stderr = stderr_of(&output);
    assert!(stderr.contains("`nook task drop 2`"), "{stderr}");
    assert_eq!(fixture.task(2).state, TaskState::Queued);
    assert_eq!(fixture.events(2), before);

    fixture.nook(&["task", "stop", "1"], 0);

    fixture.wait_until_ready(2, TaskState::Running);
    assert_eq!(fixture.task(1).state, TaskState::Error);
}

#[test]
fn a_task_that_has_ended_is_refused_and_unchanged() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    // Nook tries to push the task after `--wait` has ended, and records why it cannot.
    wait_until(LONG, || fixture.task(1).push_failed.ok_or("no push yet"));
    let before = fixture.events(1);

    let output = fixture.nook(&["task", "stop", "1"], 1);

    let stderr = stderr_of(&output);
    assert!(stderr.contains("task 1 is passed"), "{stderr}");
    assert_eq!(fixture.task(1).state, TaskState::Passed);
    assert_eq!(fixture.events(1), before);

    let output = fixture.nook(&["task", "stop", "9"], 1);
    assert!(stderr_of(&output).contains("task 9"), "{output:?}");
}
