//! Tests of what an agent tells the user: its last message and the note in it, through
//! the binary and the daemon that it starts. What a note does to a pull request is in
//! `pull_request.rs`. Those of the note protect `docs/security-model.md#what-nook-protects`,
//! "A note of the agent can only hold a task back."

mod common;

use common::project::Project;
use nook_test_support::{FakeAgent, Step};
use serde_json::json;

/// The exit code of `--wait` for a task that passed.
const PASSED: i32 = 0;
/// The exit code of `--wait` for a task that needs review.
const NEEDS_REVIEW: i32 = 6;

impl Project {
    /// Its gate passes.
    fn new() -> Self {
        let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
        Self::with_agent(
            &FakeAgent::new(),
            &format!("args = [\"{{prompt}}\"]\n{gate}"),
        )
    }

    /// The next agent changes a file and prints `message`.
    fn agent_says(&self, message: &str) {
        let agent = FakeAgent::new()
            .write("added", &format!("{message}\n"))
            .step(Step::Stdout(message.to_owned()));
        let _ = agent.write_to(self.home.path());
    }

    /// Runs a new task whose agent prints `message`.
    #[track_caller]
    fn run(&self, message: &str, code: i32) {
        self.agent_says(message);
        self.nook(&["run", "a prompt", "--wait"], code);
    }

    /// Runs task 1 again, which passed, and waits until it has passed again.
    #[track_caller]
    fn retry(&self) {
        self.nook(&["task", "drop", "1"], 0);
        self.nook(&["task", "retry", "1"], 0);
        self.wait_for(1, |details| details["state"] == "passed");
    }
}

#[test]
fn a_note_stops_a_task_whose_gates_pass_until_the_user_has_read_it() {
    let fixture = Project::new();
    let note = "A retry can hang.\n\nIt needs an issue of its own.";

    fixture.run(
        &format!("Done.\n\n<nook-note>\n{note}\n</nook-note>\n"),
        NEEDS_REVIEW,
    );

    let details = fixture.details(1);
    assert_eq!(details["checks"][0]["outcome"], "passed");
    let detail = "the agent left a note: A retry can hang.";
    assert_eq!(
        details["signals"],
        json!([{ "kind": "note_left", "subject": { "type": "note", "run": 1 }, "detail": detail }])
    );
    let left = json!({
        "text": note, "is_cut": false, "is_complete": true
    });
    assert_eq!(details["agent_runs"][0]["note"], left);
    let status = fixture.prints(&["status", "1"]);
    assert!(
        status.contains("  A retry can hang.\n\n  It needs an issue of its own.\n"),
        "{status}"
    );

    fixture.nook(&["task", "approve", "1"], 0);

    assert_eq!(fixture.details(1)["state"], "passed");
}

#[test]
fn a_note_without_its_end_is_shown_with_a_warning() {
    let fixture = Project::new();
    let message = "Done.\n<nook-note>\nA retry can hang.\n";

    fixture.run(message, NEEDS_REVIEW);

    let status = fixture.prints(&["status", "1"]);
    assert!(status.contains("  A retry can hang.\n"), "{status}");
    assert!(status.contains("this is a guess"), "{status}");
    assert_eq!(fixture.prints(&["task", "message", "1"]), message);
}

#[test]
fn no_control_character_of_an_agent_is_printed() {
    let fixture = Project::new();
    let evil = "a\u{1b}[2Jb\u{7}\u{9b}31mc\u{202e}d";

    fixture.run(
        &format!("{evil}\n<nook-note>\n{evil}\n</nook-note>\n"),
        NEEDS_REVIEW,
    );

    for args in [
        &["status"][..],
        &["status", "1"],
        &["status", "1", "--json"],
        &["task", "message", "1"],
    ] {
        let printed = fixture.prints(args);
        let bad = |c: char| (c.is_control() && c != '\n') || c == '\u{202e}';
        // JSON has the text as it is, and only escapes what would break it.
        if !args.contains(&"--json") {
            assert!(!printed.contains(bad), "{args:?}: {printed:?}");
        }
        assert!(!printed.contains('\u{1b}'), "{args:?}: {printed:?}");
    }
}

#[test]
fn the_last_message_of_every_run_can_be_read_after_a_retry() {
    let fixture = Project::new();
    fixture.run("the first\n", PASSED);
    // Too long, so that it says which log has the rest.
    fixture.agent_says(&format!("{}the second\n", "more\n".repeat(5000)));
    fixture.retry();
    let details = fixture.details(1);
    let logs = details["logs"].as_array().expect("logs is an array");
    let log = logs
        .iter()
        .find(|log| log["run"] == 2 && log["name"] == "agent")
        .and_then(|log| log["stdout"].as_str())
        .expect("the agent of run 2 has a log");
    let more = format!("The agent printed more before this: {log}\n");

    // The latest run has a last message, so nothing says which run it is from.
    let (said, note) = fixture.warns(&["task", "message", "1"]);
    assert!(said.ends_with("more\nthe second\n"));
    assert_eq!(note, more);
    let first = fixture.prints(&["task", "message", "1", "--run", "1"]);
    assert_eq!(first, "the first\n");

    // The third one says nothing, so the one before it is the last that did.
    let _ = FakeAgent::new()
        .write("added", "more\n")
        .write_to(fixture.home.path());
    fixture.retry();
    let (said, note) = fixture.warns(&["task", "message", "1"]);
    assert!(said.ends_with("more\nthe second\n"));
    let why = "This is from run 2. Run 3 has no last message.\n";
    assert_eq!(note, format!("{why}{more}"));
    // The user asked for this run, so nothing has to say which one it is.
    let (_, second) = fixture.warns(&["task", "message", "1", "--run", "2"]);
    assert_eq!(second, more);

    let why = fixture.refused(&["task", "message", "1", "--run", "3"]);
    assert!(why.contains("task 1 has no last message in run 3"), "{why}");
    let why = fixture.refused(&["task", "message", "1", "--run", "4"]);
    assert!(why.contains("no run 4; its runs are: 1, 2, 3"), "{why}");
}
