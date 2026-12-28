//! Tests of what an agent tells the user: its last message and the note in it, through
//! the binary and the daemon that it starts. What a note does to a pull request is in
//! `pull_request.rs`. Those of the note protect `docs/security-model.md#what-nook-protects`,
//! "A note of the agent can only hold a task back."

mod common;

use std::process::{Output, Stdio};

use common::{LONG, StopDaemon, wait_for_details};
use nook_core::note::FORM;
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, stderr_of, stdout_of};
use serde_json::{Value, json};

/// The exit code of `--wait` for a task that passed.
const PASSED: i32 = 0;
/// The exit code of `--wait` for a task that needs review.
const NEEDS_REVIEW: i32 = 6;

/// The registered project `app` with a gate that passes.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new().write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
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
            .stdin(Stdio::null())
            .output()
            .expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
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
        let status = || self.details();
        wait_for_details(LONG, &self.home, 1, status, |details| {
            details["state"] == "passed"
        });
    }

    #[track_caller]
    fn printed(&self, args: &[&str]) -> String {
        stdout_of(&self.nook(args, 0))
    }

    /// The `task` of `nook status 1 --json`.
    #[track_caller]
    fn details(&self) -> Value {
        let mut json: Value =
            serde_json::from_str(&self.printed(&["status", "1", "--json"])).expect("JSON");
        json["task"].take()
    }
}

#[test]
fn a_note_stops_a_task_whose_gates_pass_until_the_user_has_read_it() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let note = "A retry can hang.\n\nIt needs an issue of its own.";

    fixture.run(
        &format!("Done.\n\n<nook-note>\n{note}\n</nook-note>\n"),
        NEEDS_REVIEW,
    );

    let details = fixture.details();
    assert_eq!(details["checks"][0]["outcome"], "passed");
    let detail = "the agent left a note: A retry can hang.";
    assert_eq!(
        details["signals"],
        json!([{ "kind": "note_left", "subject": { "type": "note", "run": 1 }, "detail": detail }])
    );
    let left = json!({
        "text": note, "is_cut": false, "is_complete": true, "before_sent_back": false
    });
    assert_eq!(details["agent_runs"][0]["note"], left);
    let status = fixture.printed(&["status", "1"]);
    assert!(
        status.contains("  A retry can hang.\n\n  It needs an issue of its own.\n"),
        "{status}"
    );

    fixture.nook(&["task", "approve", "1"], 0);

    assert_eq!(fixture.details()["state"], "passed");
}

#[test]
fn an_agent_without_a_note_passes_and_its_last_message_can_be_read() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.run("I added a file.\nThat is all.\n", PASSED);

    let details = fixture.details();
    assert_eq!(details["agent_runs"][0]["note"], Value::Null);
    let said = fixture.nook(&["task", "message", "1"], 0);
    assert_eq!(stdout_of(&said), "I added a file.\nThat is all.\n");
    assert_eq!(stderr_of(&said), "");
}

#[test]
fn an_agent_that_prints_its_prompt_leaves_no_note() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let asked = "Explain this:\n<nook-note>\nhello\n</nook-note>";

    fixture.agent_says(&format!("{asked}\n\n{FORM}\nDone.\n"));
    fixture.nook(&["run", asked, "--wait"], PASSED);

    let run = &fixture.details()["agent_runs"][0];
    assert_eq!(run["prompt"], asked);
    assert_eq!(run["agent_prompt"], format!("{asked}\n\n{FORM}"));
    assert_eq!(run["note"], Value::Null);
}

#[test]
fn a_note_without_its_end_is_shown_with_a_warning() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let message = "Done.\n<nook-note>\nA retry can hang.\n";

    fixture.run(message, NEEDS_REVIEW);

    let status = fixture.printed(&["status", "1"]);
    assert!(status.contains("  A retry can hang.\n"), "{status}");
    assert!(status.contains("this is a guess"), "{status}");
    assert_eq!(fixture.printed(&["task", "message", "1"]), message);
}

#[test]
fn no_control_character_of_an_agent_is_printed() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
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
        let printed = fixture.printed(args);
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
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.run("the first\n", PASSED);
    // Too long, so that it says which log has the rest.
    fixture.agent_says(&format!("{}the second\n", "more\n".repeat(5000)));
    fixture.retry();
    let details = fixture.details();
    let logs = details["logs"].as_array().expect("logs is an array");
    let log = logs
        .iter()
        .find(|log| log["run"] == 2 && log["name"] == "agent")
        .and_then(|log| log["stdout"].as_str())
        .expect("the agent of run 2 has a log");
    let more = format!("The agent printed more before this: {log}\n");

    // The latest run has a last message, so nothing says which run it is from.
    let said = fixture.nook(&["task", "message", "1"], 0);
    assert!(stdout_of(&said).ends_with("more\nthe second\n"));
    assert_eq!(stderr_of(&said), more);
    let first = fixture.nook(&["task", "message", "1", "--run", "1"], 0);
    assert_eq!(stdout_of(&first), "the first\n");
    assert_eq!(stderr_of(&first), "");

    // The third one says nothing, so the one before it is the last that did.
    let _ = FakeAgent::new()
        .write("added", "more\n")
        .write_to(fixture.home.path());
    fixture.retry();
    let said = fixture.nook(&["task", "message", "1"], 0);
    assert!(stdout_of(&said).ends_with("more\nthe second\n"));
    let why = "This is from run 2. Run 3 has no last message.\n";
    assert_eq!(stderr_of(&said), format!("{why}{more}"));
    // The user asked for this run, so nothing has to say which one it is.
    let second = fixture.nook(&["task", "message", "1", "--run", "2"], 0);
    assert_eq!(stderr_of(&second), more);

    let silent = fixture.nook(&["task", "message", "1", "--run", "3"], 1);
    assert_eq!(stdout_of(&silent), "");
    let why = stderr_of(&silent);
    assert!(why.contains("task 1 has no last message in run 3"), "{why}");
    let why = stderr_of(&fixture.nook(&["task", "message", "1", "--run", "4"], 1));
    assert!(why.contains("no run 4; its runs are: 1, 2, 3"), "{why}");
}

#[test]
fn the_end_of_a_long_output_is_the_last_message_and_says_where_the_rest_is() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    fixture.run(&format!("{}The end.\n", "more\n".repeat(5000)), PASSED);

    let said = fixture.nook(&["task", "message", "1"], 0);
    assert!(stdout_of(&said).ends_with("more\nThe end.\n"));
    assert!(stdout_of(&said).len() <= 16 * 1024 + 1);
    let log = fixture.details()["logs"]
        .as_array()
        .expect("logs is an array")
        .iter()
        .find(|log| log["name"] == "agent")
        .and_then(|log| log["stdout"].as_str())
        .expect("the agent has a log")
        .to_owned();
    let why = stderr_of(&said);
    assert_eq!(why, format!("The agent printed more before this: {log}\n"));
}
