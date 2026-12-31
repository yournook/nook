//! Tests of the commits that a person adds to the branch of a task, in `nook status` and
//! `nook task recheck`, through the binary and the daemon.

mod common;

use std::fs;

use common::LONG;
use common::project::{NOOK, Project};
use nook_test_support::{FakeAgent, Terminal, TerminalOptions, git, stderr_of, stdout_of};
use serde_json::{Value, json};

impl Project {
    /// Its agent adds a file, and its gate wants one more, `corrected`.
    fn new() -> Self {
        let gate = "[[gate]]\nname = \"test\"\ncommand = \"test -e corrected\"\n";
        Self::with_agent(&FakeAgent::new().write("added", "x\n"), gate)
    }

    /// Task 1 runs and fails.
    #[track_caller]
    fn fail(&self) {
        self.nook(&["run", "a prompt", "--wait"], 4);
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.worktree(1), args)
    }

    /// Commits `file` in the worktree of the task, and returns the commit.
    fn commit(&self, file: &str, message: &str) -> String {
        fs::write(self.worktree(1).join(file), "x\n").expect("the file should be written");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// What `nook task recheck 1` shows in a terminal in which `keys` answer its question.
    #[track_caller]
    fn answers(&self, question: &str, keys: &[u8]) -> String {
        let mut terminal = self.open(&RECHECK, 40, 132);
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
    let fixture = Project::new();
    fixture.fail();
    let recorded = fixture.details(1)["commit"].clone();
    let commit = fixture.commit("corrected", "Correct\u{1b}[31m it");
    let named = format!("  {} Correct\\u{{1b}}[31m it (nook Test)", &commit[..7]);

    let details = fixture.details(1);
    let line = json!({
        "hash": commit, "author": "nook Test", "subject": "Correct\\u{1b}[31m it", "by": "person",
    });
    let found = json!({
        "commit": commit, "commits": [line], "count": 1, "from_base": false, "lost": [],
        "after_run": true,
    });
    assert_eq!(details["by_hand"], found);
    assert_eq!(details["commit"], recorded);
    assert_eq!(details["commits_by_hand"], json!([]));
    assert_eq!(details["worktree_now"], Value::Null);
    let list = fixture.prints(&["status"]);
    assert!(list.contains("1 commit by you · checks failed"), "{list}");
    let text = fixture.prints(&["status", "1"]);
    let fact = "1 commit by you, `nook task recheck 1` runs the gates on it\n";
    assert!(text.contains(fact), "{text}");
    let section = format!("\nin the branch now\n  By you:\n  {named}\n");
    assert!(text.contains(&section), "{text}");

    let says = fixture.prints(&RECHECK);

    assert_eq!(says, format!("By you:\n{named}\nrechecking task 1\n"));
    fixture.wait_for_state(1, "passed");
    let details = fixture.details(1);
    assert_eq!(details["commit"], commit);
    assert_eq!(details["by_hand"], Value::Null);
    assert_eq!(details["commits_by_hand"], json!([line]));
    let text = fixture.prints(&["status", "1"]);
    let section = format!("\ncommits that somebody added to those of the agent\n{named} by you\n");
    assert!(text.contains(&section), "{text}");
    assert!(!text.contains("in the branch now"), "{text}");
    assert!(!text.contains("new commits"), "{text}");
}

#[test]
fn a_rewritten_branch_is_taken_over_only_after_a_yes() {
    let fixture = Project::new();
    fixture.fail();
    let lost = fixture.git(&["rev-parse", "HEAD"]);
    fixture.git(&["reset", "-q", "--soft", "HEAD~1"]);
    let commit = fixture.commit("corrected", "All in one");
    assert_eq!(fixture.details(1)["by_hand"]["lost"][0]["hash"], lost);
    let events = fixture.events(1);

    let refused = fixture.nook(&RECHECK, 1);
    let names = stdout_of(&refused);
    let loses = format!("so the task loses them:\n  {} ", &lost[..7]);
    assert!(names.contains(&loses), "{names}");
    let says = "this makes the task lose commits, so without a terminal it needs `--yes`";
    assert!(stderr_of(&refused).contains(says), "{refused:?}");
    // Nobody would answer the question, or see it.
    for redirected in ["< /dev/null", "> /dev/null"] {
        let mut shell = fixture.home.command("/bin/sh");
        let script = format!("exec \"$0\" \"$@\" {redirected}");
        shell.args(["-c", &script, NOOK]).args(RECHECK);
        shell.current_dir(fixture.repo.path());
        let mut terminal = Terminal::spawn(shell, &TerminalOptions::default().size(40, 132));
        assert_eq!(terminal.wait_for_exit(LONG).code(), Some(1));
        let screen = terminal.screen_text();
        assert!(screen.contains(says), "{redirected}: {screen}");
    }
    let screen = fixture.answers(LOSES, b"n\r");
    assert!(screen.contains("changed nothing"), "{screen}");
    assert_eq!(fixture.events(1), events);

    let screen = fixture.answers(LOSES, b"y\r");
    assert!(screen.contains("rechecking task 1"), "{screen}");
    fixture.wait_for_state(1, "passed");
    assert_eq!(fixture.details(1)["commit"], commit);
}

#[test]
fn commits_that_may_not_be_yours_are_taken_over_only_after_a_yes() {
    let fixture = Project::new();
    fixture.fail();
    // Nook marks its own commits like this.
    let commit = fixture.commit("corrected", "Whose is it?\n\nNook-Task: app/1");

    let refused = fixture.nook(&RECHECK, 1);
    let names = stdout_of(&refused);
    assert!(names.starts_with("nook cannot tell by whom:\n"), "{names}");
    let says = "this takes over commits that may not be yours, so without a terminal";
    assert!(stderr_of(&refused).contains(says), "{refused:?}");

    fixture.nook(&["task", "recheck", "1", "--yes"], 0);
    fixture.wait_for_state(1, "passed");
    assert_eq!(fixture.details(1)["commit"], commit);
}

#[test]
fn what_is_not_committed_is_named_and_changes_nothing() {
    let fixture = Project::new();
    fixture.fail();
    fixture.commit("corrected", "Correct it");
    fs::write(fixture.worktree(1).join("more"), "x\n").expect("the file should be written");

    let now = json!({
        "uncommitted": ["more"], "more": 0, "in_the_way": null, "not_known": null,
    });
    assert_eq!(fixture.details(1)["worktree_now"], now);
    let text = fixture.prints(&["status", "1"]);
    let says = "\nin the worktree now\n  Not committed, so the gates cannot start: more\n";
    assert!(text.contains(says), "{text}");
    let events = fixture.events(1);

    let refused = fixture.nook(&RECHECK, 1);

    assert!(stderr_of(&refused).contains("more"), "{refused:?}");
    assert_eq!(fixture.events(1), events);
    assert_eq!(fixture.details(1)["by_hand"]["count"], 1);
}
