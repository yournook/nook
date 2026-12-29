//! Tests of the commits that a person adds to the branch of a task, in `nook status` and
//! `nook task recheck`, through the binary and the daemon.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use common::{LONG, StopDaemon, project, task_id};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::TaskState;
use nook_test_support::{
    FakeAgent, TempHome, Terminal, TerminalOptions, TestRepo, git, stderr_of, stdout_of, wait_until,
};
use serde_json::{Value, json};

/// The registered project `app`. Its agent adds a file, and its gate wants one more, `corrected`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new().write("added", "x\n").write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"test -e corrected\"\n",
            agent.path().display(),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    /// Task 1 runs and fails.
    #[track_caller]
    fn fail(&self) {
        self.nook(&["run", "a prompt", "--wait"], 4);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).stdin(Stdio::null()).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    fn worktree(&self) -> PathBuf {
        self.home.nook_dir().join("worktrees/app/nook-1")
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.worktree(), args)
    }

    /// Commits `file` in the worktree of the task, and returns the commit.
    fn commit(&self, file: &str, message: &str) -> String {
        fs::write(self.worktree().join(file), "x\n").expect("the file should be written");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// The `task` of `nook status 1 --json`.
    #[track_caller]
    fn details(&self) -> Value {
        let output = self.nook(&["status", "1", "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].take()
    }

    #[track_caller]
    fn text(&self, args: &[&str]) -> String {
        stdout_of(&self.nook(args, 0))
    }

    fn store(&self) -> EventStore {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    fn events(&self) -> usize {
        let events = self.store().events(task_id(1));
        events.expect("the events should be read").len()
    }

    #[track_caller]
    fn wait_until_passed(&self) {
        wait_until(LONG, || {
            let task = self.store().task(task_id(1));
            let state = task.expect("the task should be read").state;
            (state == TaskState::Passed).then_some(()).ok_or(state)
        });
    }

    /// What `nook task recheck 1` shows in a terminal in which `keys` answer its question.
    #[track_caller]
    fn answers(&self, question: &str, keys: &[u8]) -> String {
        let size = TerminalOptions::default().size(40, 132);
        let mut terminal = Terminal::spawn(self.command(&RECHECK), &size);
        terminal.wait_for_text(LONG, question);
        terminal.send(keys);
        let status = terminal.wait_for_exit(LONG);
        let screen = terminal.screen_text();
        assert!(status.success(), "{screen}");
        screen
    }
}

const RECHECK: [&str; 3] = ["task", "recheck", "1"];
const LOSES: &str = "This makes the task lose commits. Go on? [y/N]";

#[test]
fn a_recheck_names_the_commits_of_a_person_and_takes_them_over() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fail();
    let recorded = fixture.details()["commit"].clone();
    let commit = fixture.commit("corrected", "Correct\u{1b}[31m it");
    let named = format!("  {} Correct\\u{{1b}}[31m it (Nook Test)", &commit[..7]);

    let details = fixture.details();
    let line = json!({
        "hash": commit, "author": "Nook Test", "subject": "Correct\\u{1b}[31m it", "by": "person",
    });
    let found = json!({
        "commit": commit, "commits": [line], "count": 1, "from_base": false, "lost": [],
        "after_run": true,
    });
    assert_eq!(details["by_hand"], found);
    assert_eq!(details["commit"], recorded);
    assert_eq!(details["commits_by_hand"], json!([]));
    assert_eq!(details["worktree_now"], Value::Null);
    let list = fixture.text(&["status"]);
    assert!(list.contains("1 commit by you · checks failed"), "{list}");
    let text = fixture.text(&["status", "1"]);
    let fact = "1 commit by you, `nook task recheck 1` runs the gates on it\n";
    assert!(text.contains(fact), "{text}");
    let section = format!("\nin the branch now\n  By you:\n  {named}\n");
    assert!(text.contains(&section), "{text}");

    let says = fixture.text(&RECHECK);

    assert_eq!(says, format!("By you:\n{named}\nrechecking task 1\n"));
    fixture.wait_until_passed();
    let details = fixture.details();
    assert_eq!(details["commit"], commit);
    assert_eq!(details["by_hand"], Value::Null);
    assert_eq!(details["commits_by_hand"], json!([line]));
    let text = fixture.text(&["status", "1"]);
    let section = format!("\ncommits that somebody added to those of the agent\n{named} by you\n");
    assert!(text.contains(&section), "{text}");
    assert!(!text.contains("in the branch now"), "{text}");
    assert!(!text.contains("new commits"), "{text}");
}

#[test]
fn a_rewritten_branch_is_taken_over_only_after_a_yes() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fail();
    let lost = fixture.git(&["rev-parse", "HEAD"]);
    fixture.git(&["reset", "-q", "--soft", "HEAD~1"]);
    let commit = fixture.commit("corrected", "All in one");
    assert_eq!(fixture.details()["by_hand"]["lost"][0]["hash"], lost);
    let events = fixture.events();

    let refused = fixture.nook(&RECHECK, 1);
    let names = stdout_of(&refused);
    let loses = format!("so the task loses them:\n  {} ", &lost[..7]);
    assert!(names.contains(&loses), "{names}");
    let says = "this makes the task lose commits, so without a terminal it needs `--yes`";
    assert!(stderr_of(&refused).contains(says), "{refused:?}");
    let screen = fixture.answers(LOSES, b"n\r");
    assert!(screen.contains("changed nothing"), "{screen}");
    assert_eq!(fixture.events(), events);

    let screen = fixture.answers(LOSES, b"y\r");
    assert!(screen.contains("rechecking task 1"), "{screen}");
    fixture.wait_until_passed();
    assert_eq!(fixture.details()["commit"], commit);
}

#[test]
fn commits_that_may_not_be_yours_are_taken_over_only_after_a_yes() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fail();
    // Nook marks its own commits like this.
    let commit = fixture.commit("corrected", "Whose is it?\n\nNook-Task: app/1");

    let refused = fixture.nook(&RECHECK, 1);
    let names = stdout_of(&refused);
    assert!(names.starts_with("Nook cannot tell by whom:\n"), "{names}");
    let says = "this takes over commits that may not be yours, so without a terminal";
    assert!(stderr_of(&refused).contains(says), "{refused:?}");

    fixture.nook(&["task", "recheck", "1", "--yes"], 0);
    fixture.wait_until_passed();
    assert_eq!(fixture.details()["commit"], commit);
}

#[test]
fn what_is_not_committed_is_named_and_changes_nothing() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.fail();
    fixture.commit("corrected", "Correct it");
    fs::write(fixture.worktree().join("more"), "x\n").expect("the file should be written");

    let now = json!({
        "uncommitted": ["more"], "more": 0, "in_the_way": null, "not_known": null,
        "push_waits": null,
    });
    assert_eq!(fixture.details()["worktree_now"], now);
    let text = fixture.text(&["status", "1"]);
    let says = "\nin the worktree now\n  Not committed, so the gates cannot start: more\n";
    assert!(text.contains(says), "{text}");
    let events = fixture.events();

    let refused = fixture.nook(&RECHECK, 1);

    assert!(stderr_of(&refused).contains("more"), "{refused:?}");
    assert_eq!(fixture.events(), events);
    assert_eq!(fixture.details()["by_hand"]["count"], 1);
}
