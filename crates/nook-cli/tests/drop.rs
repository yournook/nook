//! Tests of `nook task drop`, through the binary and the daemon.

mod common;

use std::path::PathBuf;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::system::paths::NookDir;
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, stderr_of, stdout_of, wait_until};
use serde_json::Value;

/// A gate that passes.
const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
/// A gate that fails.
const FAILING: &str = "[[gate]]\nname = \"test\"\ncommand = \"false\"\n";

/// The registered project `app` with one slot.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `config` is what follows the agent in `nook.toml`.
    fn new(agent: &FakeAgent, config: &str) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n{config}",
            agent.path().display()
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
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }

    fn task(&self, id: u64) -> Task {
        let project = "app".parse().expect("the name is valid");
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project)
            .expect("the store should open")
            .task(TaskId::new(id).expect("the ID is valid"))
            .expect("the task should be read")
    }

    fn worktree(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}"))
    }

    fn logs(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("projects/app/logs/{id}/agent.stdout"))
    }

    fn head(&self, id: u64) -> String {
        self.repo.git(&["rev-parse", &format!("nook/{id}")])
    }

    /// The IDs of `nook status --json` with `options`.
    fn listed(&self, options: &[&str]) -> Vec<u64> {
        let output = self.nook(&[&["status", "--json"], options].concat(), 0);
        let json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        let tasks = json["tasks"].as_array().expect("an array").iter();
        tasks
            .map(|task| task["id"].as_u64().expect("a number"))
            .collect()
    }
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "What a task made goes with its worktree."
#[test]
fn a_dropped_task_keeps_its_branch_its_logs_and_the_note_in_each_state() {
    let changes = || FakeAgent::new().step(Step::Stdout("from the agent\n".to_owned()));
    let cases = [
        (changes().write("added", "x\n"), PASSING, 0, "passed"),
        (changes().write("added", "x\n"), FAILING, 4, "failed"),
        (changes(), PASSING, 6, "needs_review"),
        (
            changes()
                .write("added", "x\n")
                .commit("by the agent")
                .step(Step::Exit(1)),
            PASSING,
            5,
            "error",
        ),
    ];
    for (agent, config, code, state) in cases {
        let fixture = Fixture::new(&agent, config);
        let _stop = StopDaemon(&fixture.home);
        fixture.nook(&["run", "a prompt", "--wait"], code);
        assert_eq!(fixture.task(1).state.as_str(), state);
        let head = fixture.head(1);

        let output = fixture.nook(&["task", "drop", "1", "--note", "superseded by 9"], 0);

        let stdout = stdout_of(&output);
        assert!(stdout.starts_with("dropped task 1\n"), "{stdout}");
        let task = fixture.task(1);
        assert_eq!(task.state, TaskState::Dropped);
        assert_eq!(task.reason, "superseded by 9");
        assert!(!fixture.worktree(1).exists(), "{state}");
        assert_eq!(fixture.head(1), head, "{state}");
        let log = std::fs::read_to_string(fixture.logs(1)).expect("the log should be there");
        assert_eq!(log, "from the agent\n");
        let details = stdout_of(&fixture.nook(&["status", "1"], 0));
        assert!(details.contains("superseded by 9"), "{details}");
        assert!(details.contains("/logs/1/agent."), "{details}");
    }
}

#[test]
fn the_name_of_a_branch_cannot_control_the_terminal() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    let _stop = StopDaemon(&fixture.home);
    let run = ["run", "a prompt", "--wait", "--branch", "fix\u{202e}x"];
    fixture.nook(&run, 0);

    let stdout = stdout_of(&fixture.nook(&["task", "drop", "1"], 0));

    assert!(
        stdout.ends_with("kept the branch fix\\u{202e}x\n"),
        "{stdout}"
    );
}

#[test]
fn a_queued_task_is_cancelled_and_a_running_one_is_refused() {
    let home = TempHome::new();
    let gate = home.path().join("never");
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::WaitForFile(gate));
    let fixture = Fixture::new(&agent, PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.nook(&["run", "a prompt"], 0);
    let ready = fixture.worktree(1).join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });

    let output = fixture.nook(&["task", "drop", "2"], 0);

    assert_eq!(
        stdout_of(&output),
        "dropped task 2, which had not started\n"
    );
    assert_eq!(fixture.task(2).state, TaskState::Dropped);
    assert_eq!(fixture.task(2).reason, "dropped by the user");

    let refused = fixture.nook(&["task", "drop", "1"], 1);
    let stderr = stderr_of(&refused);
    assert!(stderr.contains("task 1 is running"), "{stderr}");
    assert!(ready.exists());

    // It never ran, so a retry starts it from the beginning.
    fixture.nook(&["task", "stop", "1"], 0);
    fixture.nook(&["task", "retry", "2"], 0);
    let ready = fixture.worktree(2).join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });
}

#[test]
fn uncommitted_changes_are_in_a_commit_on_the_branch() {
    let agent = FakeAgent::new()
        .write("nook.toml", "broken by the agent")
        .write("new file", "untracked\n")
        .step(Step::Exit(1));
    let fixture = Fixture::new(&agent, PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 5);
    let before = fixture.head(1);

    let output = fixture.nook(&["task", "drop", "1", "--note", "wrong way"], 0);

    let head = fixture.head(1);
    assert_ne!(head, before);
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/1^"]), before);
    let shown = |path: &str| fixture.repo.git(&["show", &format!("nook/1:{path}")]);
    assert_eq!(shown("nook.toml"), "broken by the agent");
    assert_eq!(shown("new file"), "untracked");
    assert!(!fixture.worktree(1).exists());
    // Both places say where the changes went.
    let short = &head[..12];
    let stdout = stdout_of(&output);
    assert!(stdout.contains(short), "{stdout}");
    let reason = fixture.task(1).reason;
    assert_eq!(
        reason,
        format!("wrong way (uncommitted changes are in commit {short})")
    );
}

#[test]
fn a_copied_file_that_was_edited_is_not_removed_without_a_word() {
    let agent = FakeAgent::new().write("added", "x\n");
    let home = TempHome::new();
    let torn_down = home.path().join("torn_down");
    let config = format!(
        "[worktree]\ncopy = [\".env\"]\nteardown = \"touch '{}'\"\n{PASSING}",
        torn_down.display()
    );
    let fixture = Fixture::new(&agent, &config);
    let _stop = StopDaemon(&fixture.home);
    // Not ignored, so git lists the copy.
    fixture.repo.write(".env", "TOKEN=1\n");
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let copy = fixture.worktree(1).join(".env");
    std::fs::write(&copy, "TOKEN=2\n").expect("the copy should be written");
    let head = fixture.head(1);

    let refused = fixture.nook(&["task", "drop", "1"], 1);

    let stderr = stderr_of(&refused);
    assert!(stderr.contains(".env"), "{stderr}");
    assert_eq!(fixture.task(1).state, TaskState::Passed);
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "TOKEN=2\n");
    assert_eq!(fixture.head(1), head);
    // The task stays, so it still needs its database.
    assert!(!torn_down.exists());

    std::fs::write(&copy, "TOKEN=1\n").expect("the copy should be written");
    fixture.nook(&["task", "drop", "1"], 0);
    assert!(torn_down.exists());
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.head(1), head);
}

#[test]
fn a_teardown_that_fails_is_named_and_its_output_is_in_the_log() {
    let agent = FakeAgent::new().write("added", "x\n");
    let config = format!("[worktree]\nteardown = \"echo no server; exit 3\"\n{PASSING}");
    let fixture = Fixture::new(&agent, &config);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    fixture.nook(&["run", "a prompt", "--wait"], 0);

    let dropped = fixture.nook(&["task", "drop", "1"], 0);
    let cleaned = fixture.nook(&["task", "clean", "2"], 0);

    let warning = "warning: the teardown exited with code 3, see its log; \
                   what it should delete may still be there\n";
    assert_eq!(stderr_of(&dropped), warning);
    assert_eq!(stderr_of(&cleaned), warning);
    for id in 1..=2 {
        assert!(!fixture.worktree(id).exists());
        let log = fixture.nook(&["task", "log", &id.to_string(), "teardown"], 0);
        assert_eq!(stdout_of(&log), "no server\n");
    }
}

#[test]
fn closed_tasks_are_listed_apart_from_the_open_ones() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    let _stop = StopDaemon(&fixture.home);
    for _ in 1..=3 {
        fixture.nook(&["run", "a prompt", "--wait"], 0);
    }
    fixture.nook(&["task", "clean", "1"], 0);
    fixture.nook(&["task", "drop", "2", "--note", "not needed"], 0);

    let open = stdout_of(&fixture.nook(&["status"], 0));
    assert!(open.contains("nook/3"), "{open}");
    assert!(!open.contains("nook/1"), "{open}");
    assert!(!open.contains("nook/2"), "{open}");
    assert!(open.contains("2 closed tasks"), "{open}");

    let closed = stdout_of(&fixture.nook(&["status", "--closed"], 0));
    assert!(closed.contains("nook/1"), "{closed}");
    assert!(closed.contains("not needed"), "{closed}");
    assert!(!closed.contains("nook/3"), "{closed}");

    let mut all = fixture.listed(&[]);
    all.sort_unstable();
    assert_eq!(all, [1, 2, 3]);
    let mut only_closed = fixture.listed(&["--closed"]);
    only_closed.sort_unstable();
    assert_eq!(only_closed, [1, 2]);

    // Their logs can be deleted.
    fixture.nook(&["task", "delete-logs", "2"], 0);
    assert!(!fixture.logs(2).exists());
}
