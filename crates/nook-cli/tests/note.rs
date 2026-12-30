//! Tests of what an agent tells the user: its last message and the note in it, through
//! the binary and the daemon that it starts. What a note does to a pull request is in
//! `pull_request.rs`. Those of the note protect `docs/security-model.md#what-nook-protects`,
//! "A note of the agent can only hold a task back."

mod common;

use common::project::Project;
use nook_core::records::note::FORM;
use nook_test_support::{FakeAgent, Step};
use serde_json::{Value, json};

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
fn an_agent_without_a_note_passes_and_its_last_message_can_be_read() {
    let fixture = Project::new();

    fixture.run("I added a file.\nThat is all.\n", PASSED);

    let details = fixture.details(1);
    assert_eq!(details["agent_runs"][0]["note"], Value::Null);
    let said = fixture.prints(&["task", "message", "1"]);
    assert_eq!(said, "I added a file.\nThat is all.\n");
}

#[test]
fn an_agent_that_prints_its_prompt_leaves_no_note() {
    let fixture = Project::new();
    let asked = "Explain this:\n<nook-note>\nhello\n</nook-note>";

    fixture.agent_says(&format!("{asked}\n\n{FORM}\nDone.\n"));
    fixture.nook(&["run", asked, "--wait"], PASSED);

    let run = &fixture.details(1)["agent_runs"][0];
    assert_eq!(run["prompt"], asked);
    assert_eq!(run["agent_prompt"], format!("{asked}\n\n{FORM}"));
    assert_eq!(run["note"], Value::Null);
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

#[test]
fn the_end_of_a_long_output_is_the_last_message_and_says_where_the_rest_is() {
    let fixture = Project::new();

    fixture.run(&format!("{}The end.\n", "more\n".repeat(5000)), PASSED);

    let (said, note) = fixture.warns(&["task", "message", "1"]);
    assert!(said.ends_with("more\nThe end.\n"));
    assert!(said.len() <= 16 * 1024 + 1);
    let log = fixture.details(1)["logs"]
        .as_array()
        .expect("logs is an array")
        .iter()
        .find(|log| log["name"] == "agent")
        .and_then(|log| log["stdout"].as_str())
        .expect("the agent has a log")
        .to_owned();
    assert_eq!(note, format!("The agent printed more before this: {log}\n"));
}
