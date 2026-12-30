//! Tests of `nook task stop`, through the binary and the daemon.

mod common;

use std::path::PathBuf;

use common::LONG;
use common::project::{FAKE, Project};
use nook_core::records::task::TaskState;
use nook_test_support::{FakeAgent, Step, TempHome, stderr_of, wait_until};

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

impl Project {
    /// `config` continues the `[[agent]]` entry of `nook.toml`. `{waiting}` in it
    /// is the path of a [`waiting`] script.
    fn new(agent: &FakeAgent, config: &str) -> Self {
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        let _ = waiting().write_to(&home.path().join("waiting"));
        let config = config.replace("{waiting}", "{home}/waiting/agent.sh");
        Self::create(
            home,
            &[],
            &format!(
                "max_parallel = 1
{FAKE}{config}"
            ),
        )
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
}

/// Stops a task while a [`waiting`] script runs in `state`.
#[track_caller]
fn assert_stopped(agent: &FakeAgent, config: &str, state: TaskState, reason: &str) {
    let fixture = Project::new(agent, config);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(1, state);

    let output = fixture.prints(&["task", "stop", "1"]);

    // Read at once: the command returns only when the task has ended.
    let task = fixture.task(1);
    assert_eq!(
        (task.state, task.reason.as_str()),
        (TaskState::Error, reason)
    );
    fixture.assert_no_process_left(1);
    assert_eq!(output, format!("stopped task 1: {reason}\n"));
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
    let fixture = Project::new(&waiting(), PASSING);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.wait_until_ready(1, TaskState::Running);
    let before = fixture.events(2);

    let stderr = fixture.refused(&["task", "stop", "2"]);
    assert!(stderr.contains("`nook task drop 2`"), "{stderr}");
    assert_eq!(fixture.task(2).state, TaskState::Queued);
    assert_eq!(fixture.events(2), before);

    fixture.nook(&["task", "stop", "1"], 0);

    fixture.wait_until_ready(2, TaskState::Running);
    assert_eq!(fixture.task(1).state, TaskState::Error);
}

#[test]
fn a_task_that_has_ended_is_refused_and_unchanged() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    // Nook tries to push the task after `--wait` has ended, and records why it cannot.
    wait_until(LONG, || fixture.task(1).push_failed.ok_or("no push yet"));
    let before = fixture.events(1);

    let stderr = fixture.refused(&["task", "stop", "1"]);
    assert!(stderr.contains("task 1 is passed"), "{stderr}");
    assert_eq!(fixture.task(1).state, TaskState::Passed);
    assert_eq!(fixture.events(1), before);

    let output = fixture.nook(&["task", "stop", "9"], 1);
    assert!(stderr_of(&output).contains("task 9"), "{output:?}");
}
