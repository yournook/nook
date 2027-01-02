mod common;

use std::path::PathBuf;

use common::LONG;
use common::project::{FAKE, Project};
use nook_core::records::task::TaskState;
use nook_test_support::{FakeAgent, Step, TempHome, wait_until};

const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
const FAILING: &str = "[[gate]]\nname = \"test\"\ncommand = \"false\"\n";

impl Project {
    /// With one slot. `config` is what follows the agent in `nook.toml`.
    fn new(agent: &FakeAgent, config: &str) -> Self {
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        Self::create(home, &[], &format!("max_parallel = 1\n{FAKE}{config}"))
    }

    fn logs(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("projects/app/logs/{id}/agent.stdout"))
    }

    fn head(&self, id: u64) -> String {
        self.repo.git(&["rev-parse", &format!("nook/{id}")])
    }

    fn listed(&self, options: &[&str]) -> Vec<u64> {
        let json = self.json(&[&["status", "--json"], options].concat());
        let tasks = json["tasks"].as_array().expect("an array").iter();
        tasks
            .map(|task| task["id"].as_u64().expect("a number"))
            .collect()
    }
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "What a task made goes with its worktree."
#[test]
fn a_dropped_task_keeps_its_branch_its_logs_and_the_note() {
    let agent = FakeAgent::new()
        .step(Step::Stdout("from the agent\n".to_owned()))
        .write("added", "x\n");
    let fixture = Project::new(&agent, FAILING);
    fixture.nook(&["run", "a prompt", "--wait"], 4);
    assert_eq!(fixture.task(1).state, TaskState::Failed);
    let head = fixture.head(1);

    let stdout = fixture.prints(&["task", "drop", "1", "--note", "superseded by 9"]);

    assert!(stdout.starts_with("dropped task 1\n"), "{stdout}");
    let task = fixture.task(1);
    assert_eq!(task.state, TaskState::Dropped);
    assert_eq!(task.reason, "superseded by 9");
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.head(1), head);
    let log = std::fs::read_to_string(fixture.logs(1)).expect("the log should be there");
    assert_eq!(log, "from the agent\n");
    let details = fixture.prints(&["status", "1"]);
    assert!(details.contains("superseded by 9"), "{details}");
    assert!(details.contains("/logs/1/agent."), "{details}");
}

#[test]
fn the_name_of_a_branch_cannot_control_the_terminal() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    let run = ["run", "a prompt", "--wait", "--branch", "fix\u{202e}x"];
    fixture.nook(&run, 0);

    let stdout = fixture.prints(&["task", "drop", "1"]);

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
    let fixture = Project::new(&agent, PASSING);
    fixture.nook(&["run", "a prompt"], 0);
    fixture.nook(&["run", "a prompt"], 0);
    let ready = fixture.worktree(1).join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });

    let output = fixture.prints(&["task", "drop", "2"]);

    assert_eq!(output, "dropped task 2, which had not started\n");
    assert_eq!(fixture.task(2).state, TaskState::Dropped);
    assert_eq!(fixture.task(2).reason, "dropped by the user");

    let stderr = fixture.refused(&["task", "drop", "1"]);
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
    let fixture = Project::new(&agent, PASSING);
    fixture.nook(&["run", "a prompt", "--wait"], 5);
    let before = fixture.head(1);

    let stdout = fixture.prints(&["task", "drop", "1", "--note", "wrong way"]);

    let head = fixture.head(1);
    assert_ne!(head, before);
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/1^"]), before);
    let shown = |path: &str| fixture.repo.git(&["show", &format!("nook/1:{path}")]);
    assert_eq!(shown("nook.toml"), "broken by the agent");
    assert_eq!(shown("new file"), "untracked");
    assert!(!fixture.worktree(1).exists());
    let short = &head[..12];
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
    let fixture = Project::new(&agent, &config);
    // Not ignored, so git lists the copy.
    fixture.repo.write(".env", "TOKEN=1\n");
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    let copy = fixture.worktree(1).join(".env");
    std::fs::write(&copy, "TOKEN=2\n").expect("the copy should be written");
    let head = fixture.head(1);

    let refused = fixture.refused(&["task", "drop", "1"]);

    let stderr = refused;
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
    let fixture = Project::new(&agent, &config);
    fixture.nook(&["run", "a prompt", "--wait"], 0);
    fixture.nook(&["run", "a prompt", "--wait"], 0);

    let (_, dropped) = fixture.warns(&["task", "drop", "1"]);
    let (_, cleaned) = fixture.warns(&["task", "clean", "2"]);

    let warning = "warning: the teardown exited with code 3, see its log; \
                   what it should delete may still be there\n";
    assert_eq!(dropped, warning);
    assert_eq!(cleaned, warning);
    for id in 1..=2 {
        assert!(!fixture.worktree(id).exists());
        let log = fixture.prints(&["task", "log", &id.to_string(), "teardown"]);
        assert_eq!(log, "no server\n");
    }
}

/// docs/task-model.md#what-changes-while-a-task-is-closed
#[test]
fn what_changed_during_the_teardown_is_named_by_the_command_and_by_the_history() {
    let agent = FakeAgent::new().write("added", "x\n");
    let config = format!("[worktree]\nteardown = \"echo late >> added\"\n{PASSING}");
    let fixture = Project::new(&agent, &config);
    for (id, close) in [(1, "drop"), (2, "clean")] {
        fixture.nook(&["run", "a prompt", "--wait"], 0);
        let id = &id.to_string();

        let printed = fixture.prints(&["task", close, id]);

        let history = fixture.prints(&["task", "history", id]);
        let text = "what changed in the worktree while nook closed the task is in commit ";
        let kept = |output: &str| {
            let line = output.lines().find(|line| line.contains(text));
            let line = line.unwrap_or_else(|| panic!("{output}"));
            line[line.find(text).unwrap()..].to_owned()
        };
        assert_eq!(kept(&history), kept(&printed));
        let (_, show) = printed.trim_end().split_once("with git ").unwrap();
        let shown = fixture.repo.git(&show.split(' ').collect::<Vec<_>>());
        assert!(shown.contains("+late"), "{shown}");
    }
}

#[test]
fn closed_tasks_are_listed_apart_from_the_open_ones() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"), PASSING);
    for _ in 1..=3 {
        fixture.nook(&["run", "a prompt", "--wait"], 0);
    }
    fixture.nook(&["task", "clean", "1"], 0);
    fixture.nook(&["task", "drop", "2", "--note", "not needed"], 0);

    let open = fixture.prints(&["status"]);
    assert!(open.contains("nook/3"), "{open}");
    assert!(!open.contains("nook/1"), "{open}");
    assert!(!open.contains("nook/2"), "{open}");
    assert!(open.contains("2 closed tasks"), "{open}");

    let closed = fixture.prints(&["status", "--closed"]);
    assert!(closed.contains("nook/1"), "{closed}");
    assert!(closed.contains("not needed"), "{closed}");
    assert!(!closed.contains("nook/3"), "{closed}");

    let mut all = fixture.listed(&[]);
    all.sort_unstable();
    assert_eq!(all, [1, 2, 3]);
    let mut only_closed = fixture.listed(&["--closed"]);
    only_closed.sort_unstable();
    assert_eq!(only_closed, [1, 2]);

    fixture.nook(&["task", "delete-logs", "2"], 0);
    assert!(!fixture.logs(2).exists());
}
