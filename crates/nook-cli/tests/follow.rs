//! Tests of following a pull request until it is merged in the terminal UI, against a
//! real daemon, a fake agent, and a GitHub that is a directory.

mod common;

use std::fs;

use common::project::{FAKE, GitHubProject};
use common::{LONG, StopDaemon};
use nook_core::records::task::TaskState;
use nook_test_support::{
    LabeledIssue, Merge, TempHome, Terminal, stdout_of, wait_until, write_executable,
};
use serde_json::{Value, json};

/// What the agent runs. In a conversation, it records what it was told and runs the line
/// that the user types.
const AGENT: &str = r#"
if [ "$1" = work ]; then echo mine > code; exit; fi
printf '%s' "$2" > "$home/part"
mv "$home/part" "$home/told"
echo ready
read -r line
eval "$line"
"#;

impl GitHubProject {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        let dir = home.path().display();
        write_executable(
            &agent,
            &format!("#!/bin/sh\nset -eu\nhome='{dir}'\n{AGENT}"),
        );
        let rest = "args = [\"work\", \"{prompt}\"]\ninteractive_args = [\"talk\", \"{prompt}\"]\n\
                    [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
                    [pull_request]\nauto = false\n";
        let mut fixture = Self::create(home, &[("code", "base\n")], &format!("{FAKE}{rest}"));
        fixture.project.env = vec![("NOOK_FOLLOW_EVERY_MS", "50".to_owned())];
        fixture
    }

    /// Starts the daemon, lets task 1 pass, and opens its pull request in the terminal.
    fn start(&self) -> Terminal {
        self.nook(&["daemon", "start"], 0);
        self.nook(&["run", "--wait", "Change the code"], 0);
        let terminal = self.open(&[], 40, 132);
        terminal.wait_for_text(LONG, "Change the code");
        self.push(&terminal);
        terminal
    }

    #[track_caller]
    fn push(&self, terminal: &Terminal) {
        terminal.send(b"p");
        terminal.wait_for_text(LONG, "into      ");
        terminal.send(b"\r");
        terminal.wait_for_text(LONG, "Task 1 is in pull request #1.");
        terminal.esc_until_gone(LONG, "Task 1 is in pull request #1.");
        assert_eq!(self.github.branch("nook/1"), self.task(1).commit);
    }

    /// Talks with the agent, who runs `line`, until the task has stopped. Returns what
    /// the agent was told.
    #[track_caller]
    fn talk(&self, terminal: &Terminal, line: &str) -> String {
        terminal.send(b"it");
        let told = self.path("told");
        let told = wait_until(LONG, || fs::read_to_string(&told));
        terminal.wait_for_text(LONG, "ready");
        terminal.send(format!("{line}\r").as_bytes());
        terminal.wait_for_text(LONG, "PR #1 lacks the last commit");
        assert_eq!(self.task(1).state, TaskState::Passed);
        told
    }
}

/// Waits until the board has so many tasks under Needs you and Ready.
#[track_caller]
fn wait_for_columns(terminal: &Terminal, [needs_you, ready]: [usize; 2]) {
    let expected = format!("Needs you {needs_you} Ready {ready}");
    terminal.wait_for(LONG, |screen| {
        let text = screen.contents();
        let words: Vec<&str> = text.split_whitespace().collect();
        words.join(" ").contains(&expected).then_some(())
    });
}

#[test]
fn the_status_says_when_the_issues_were_read_and_why_not() {
    let fixture = GitHubProject::new();
    // An issue without the label gets no task and is not named.
    fixture.github.set_labeled_issues(&[LabeledIssue {
        labels: &["bug"],
        ..LabeledIssue::new(7)
    }]);
    let status = |args: &[&str]| {
        let output = fixture.command(&[&["status"], args].concat()).output();
        stdout_of(&output.expect("nook should run"))
    };
    let started = fixture.command(&["daemon", "start"]).status();
    assert!(started.expect("nook should run").success());
    let _stop = StopDaemon(&fixture.home);
    let without = "the project \"app\" has no tasks\n";
    assert_eq!(status(&[]), without);

    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(settings, "[github.issues]\nsync = true\n").unwrap();
    let wait_for = |expected: &str| {
        wait_until(LONG, || {
            let text = status(&[]);
            text.contains(expected).then_some(text.clone()).ok_or(text)
        })
    };
    let read = wait_for("read");
    let start = format!("{without}\nissues labeled \"nook\": read ");
    assert!(read.starts_with(&start), "{read}");
    assert!(read.ends_with(" ago\n"), "{read}");

    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    let failed = wait_for("502");
    assert!(failed.starts_with(&start), "{failed}");
    assert!(
        failed.ends_with(" ago, Bad Gateway (HTTP 502)\n"),
        "{failed}"
    );
    let json: Value = serde_json::from_str(&status(&["--json"])).expect("it is JSON");
    assert_eq!(json["issues"]["label"], "nook");
    assert_eq!(json["issues"]["repository"], "yournook/app");
    assert_eq!(json["issues"]["problem"], "Bad Gateway (HTTP 502)");
    assert!(json["issues"]["last_read_ms"].is_u64(), "{json}");
    assert_eq!(json["tasks"], json!([]));
}

#[test]
fn the_card_and_the_details_follow_the_checks_and_the_reviews() {
    let fixture = GitHubProject::new();
    let terminal = fixture.start();
    wait_for_columns(&terminal, [0, 1]);

    fixture.github.set_checks(1, &[("build", None)]);
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "▸ build");

    fixture.github.set_checks(1, &[("build", Some("FAILURE"))]);
    terminal.wait_for_text(LONG, "✗ build");
    terminal.esc_until_gone(LONG, "checks on GitHub");
    terminal.wait_for_text(LONG, "CI failed: build");
    wait_for_columns(&terminal, [1, 0]);
    assert_eq!(fixture.task(1).state, TaskState::Passed);

    // Run again on GitHub, it goes back without a key press.
    fixture.github.set_checks(1, &[("build", Some("SUCCESS"))]);
    wait_for_columns(&terminal, [0, 1]);
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "✓ build");

    fixture.github.set_reviews(1, &[("R1", "mika", "APPROVED")]);
    terminal.wait_for_text(LONG, "approved by mika");

    fixture
        .github
        .set_reviews(1, &[("R2", "mika", "CHANGES_REQUESTED")]);
    terminal.wait_for_text(LONG, "changes requested by mika");
    terminal.esc_until_gone(LONG, "checks on GitHub");
    terminal.wait_for_text(LONG, "PR changes requested");
    wait_for_columns(&terminal, [1, 0]);
    assert_eq!(fixture.task(1).state, TaskState::Passed);
}

#[test]
fn requested_changes_are_made_in_a_conversation_and_pushed_until_the_merge() {
    let fixture = GitHubProject::new();
    let terminal = fixture.start();
    let first = fixture.github.branch("nook/1").unwrap();
    fixture
        .github
        .set_line_comments(1, &[("mika", "code", 1, "Say ours.", false)]);
    fixture
        .github
        .set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    terminal.wait_for_text(LONG, "PR changes requested");

    let told = fixture.talk(&terminal, "echo ours > code");
    assert!(told.contains("> Say ours."), "{told}");
    fixture.push(&terminal);

    let pushed = fixture.github.branch("nook/1").unwrap();
    let parent = fixture.repo.git(&["rev-parse", &format!("{pushed}^")]);
    assert_eq!(parent, first);
    assert_eq!(fixture.github.pull_requests().len(), 1);

    fixture.github.merge(1, Merge::Squash);
    // The details that were open say how it ended.
    terminal.wait_for_text(LONG, "✓ merged  PR #1");
    terminal.wait_for_text(LONG, "1 closed");
    assert_eq!(fixture.task(1).state, TaskState::Merged);
}
