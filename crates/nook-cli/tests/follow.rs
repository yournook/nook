//! Tests of following a pull request until it is merged in the terminal UI, against a
//! real daemon, a fake agent, and a GitHub that is a directory.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_test_support::{
    FakeGitHub, LabeledIssue, Merge, SaidLater, TempHome, Terminal, TerminalOptions, TestRepo,
    stdout_of, wait_until, write_executable,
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

/// The registered project `app` with task 1 in pull request 1.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = home.path().join("agent.sh");
        let dir = home.path().display();
        write_executable(
            &agent,
            &format!("#!/bin/sh\nset -eu\nhome='{dir}'\n{AGENT}"),
        );
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("code", "base\n");
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"work\", \"{{prompt}}\"]\n\
             interactive_args = [\"talk\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.display()
        ));
        repo.commit("initial commit");
        github.be_origin_of(&repo);
        home.register_project("app", repo.path());
        Self { home, repo, github }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .env("NOOK_FOLLOW_EVERY_MS", "50")
            .current_dir(self.repo.path());
        command
    }

    /// Starts the daemon, lets task 1 pass, and opens its pull request in the terminal.
    fn open(&self) -> (StopDaemon<'_>, Terminal) {
        let started = self.command(&["daemon", "start"]).status();
        assert!(started.expect("nook should run").success());
        let stop = StopDaemon(&self.home);
        let run = self.command(&["run", "--wait", "Change the code"]).status();
        assert!(run.expect("nook should run").success());
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(self.command(&[]), &size);
        terminal.wait_for_text(LONG, "Change the code");
        self.push(&terminal);
        (stop, terminal)
    }

    #[track_caller]
    fn push(&self, terminal: &Terminal) {
        terminal.send(b"p");
        terminal.wait_for_text(LONG, "into      ");
        terminal.send(b"\r");
        terminal.wait_for_text(LONG, "Task 1 is in pull request #1.");
        terminal.esc_until_gone(LONG, "Task 1 is in pull request #1.");
        assert_eq!(self.github.branch("nook/1"), self.task().commit);
    }

    /// Talks with the agent, who runs `line`, until the task has stopped. Returns what
    /// the agent was told.
    #[track_caller]
    fn talk(&self, terminal: &Terminal, line: &str) -> String {
        terminal.send(b"it");
        let told = self.home.path().join("told");
        let told = wait_until(LONG, || fs::read_to_string(&told));
        terminal.wait_for_text(LONG, "ready");
        terminal.send(format!("{line}\r").as_bytes());
        terminal.wait_for_text(LONG, "PR #1 lacks the last commit");
        assert_eq!(self.task().state, TaskState::Passed);
        told
    }

    fn task(&self) -> Task {
        let nook = NookDir::new(self.home.nook_dir());
        let store = EventStore::open(&nook, &"app".parse().unwrap()).expect("it should open");
        store.task(TaskId::new(1).unwrap()).expect("it is there")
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
    let fixture = Fixture::new();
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
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.open();
    wait_for_columns(&terminal, [0, 1]);

    fixture.github.set_checks(1, &[("build", None)]);
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "▸ build");

    fixture.github.set_checks(1, &[("build", Some("FAILURE"))]);
    terminal.wait_for_text(LONG, "✗ build");
    terminal.esc_until_gone(LONG, "checks on GitHub");
    terminal.wait_for_text(LONG, "CI failed: build");
    wait_for_columns(&terminal, [1, 0]);
    assert_eq!(fixture.task().state, TaskState::Passed);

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
    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[test]
fn a_label_on_a_closed_pull_request_drops_the_task_and_nook_says_who_set_it() {
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.open();
    fixture.github.close(1);
    terminal.wait_for_text(LONG, "PR was closed without a merge");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "the pull request gets the label \"nook: wontfix\"");
    let status = |args: &[&str]| {
        let output = fixture.command(&[&["status", "1"], args].concat()).output();
        stdout_of(&output.expect("nook should run"))
    };
    let json = || -> Value { serde_json::from_str(&status(&["--json"])).expect("it is JSON") };
    let task = &json()["task"];
    let ways = json!([{ "rule": "label", "refused": false }]);
    assert_eq!(task["drop_rules"], ways);
    assert_eq!(task["rule_put_off"], Value::Null);
    assert_eq!(task["closing_rules"], json!([]));

    let labels = &[("nook: wontfix", Some("mika"))];
    fixture.github.set_pull_request_labels(1, labels);
    wait_until(LONG, || {
        let task = fixture.task();
        (task.state == TaskState::Dropped)
            .then_some(())
            .ok_or(task.reason)
    });

    let why = "PR #1 was closed, and it has the label \"nook: wontfix\" from mika";
    let text = status(&[]);
    assert!(
        text.contains("\nrules about the closed pull request\n  "),
        "{text}"
    );
    let line = format!(" ago  dropped by a rule: {why}\n");
    assert!(text.contains(&line), "{text}");
    let task = &json()["task"];
    assert_eq!(task["reason"], format!("dropped by a rule: {why}"));
    assert_eq!(task["drop_rules"], json!([]));
    let mut rule = task["closing_rules"][0].clone();
    assert!(rule["at_ms"].take().is_u64(), "{task}");
    let expected = json!({
        "pull_request": 1, "rule": "label", "by": "mika", "at_ms": null, "not_dropped": null,
    });
    assert_eq!(rule, expected);
}

#[test]
fn a_comment_on_a_closed_pull_request_has_the_task_done_again_and_nook_says_why() {
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.open();
    fixture.github.close(1);
    terminal.wait_for_text(LONG, "PR was closed without a merge");
    terminal.send(b"\r");
    let way = "somebody with rights writes the comment \"/nook retry\"";
    terminal.wait_for_text(LONG, way);
    let status = |args: &[&str]| {
        let output = fixture.command(&[&["status", "1"], args].concat()).output();
        stdout_of(&output.expect("nook should run"))
    };
    let json = || -> Value { serde_json::from_str(&status(&["--json"])).expect("it is JSON") };
    assert_eq!(json()["task"]["takes_a_comment"], true);

    let comment = SaidLater::new("/nook retry Use a table");
    fixture.github.say(1, &comment);
    wait_until(LONG, || {
        let task = fixture.task();
        (task.runs == 2 && task.state == TaskState::Passed)
            .then_some(())
            .ok_or(task.reason)
    });

    let why = "PR #1 was closed, and noor wrote \"/nook retry Use a table\"";
    let text = status(&[]);
    let line = format!(" ago  done again by a rule: {why}\n");
    assert!(text.contains(&line), "{text}");
    let task = &json()["task"];
    assert_eq!(task["takes_a_comment"], false);
    let mut rule = task["closing_rules"][0].clone();
    assert!(rule["at_ms"].take().is_u64(), "{task}");
    let url = "https://github.com/yournook/app/pull/1#issuecomment-IC_1";
    let expected = json!({
        "pull_request": 1, "rule": "retry", "by": "noor", "at_ms": null, "not_dropped": null,
        "comment": { "id": "IC_1", "url": url, "reason": "Use a table" },
    });
    assert_eq!(rule, expected);
}

#[test]
fn the_status_says_what_keeps_a_rule_from_dropping_the_task_and_whether_it_is_tried_again() {
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.open();
    fixture.github.close(1);
    terminal.wait_for_text(LONG, "PR was closed without a merge");
    let status_with = |wanted: &str| {
        wait_until(LONG, || {
            let output = fixture.command(&["status", "1"]).output();
            let text = stdout_of(&output.expect("nook should run"));
            text.contains(wanted).then_some(()).ok_or(text)
        });
    };
    let worktree = fixture.home.nook_dir().join("worktrees/app/nook-1");
    fs::write(worktree.join("left"), "not committed\n").unwrap();
    let lock = fixture.repo.path().join(".git/refs/heads/nook/1.lock");
    fs::write(&lock, "").unwrap();
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "the pull request gets the label");

    let labels = &[("nook: wontfix", Some("mika"))];
    fixture.github.set_pull_request_labels(1, labels);
    status_with("but Nook could not drop the task yet, and tries again: ");
    // The details are open since before that, and list the rule without a key.
    terminal.wait_for_text(LONG, "PR #1 was closed, and it has the label");
    terminal.send(b"j");
    terminal.wait_for_text(LONG, "could not drop the task yet, and tries again");

    let worktree = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);
    fs::remove_file(&lock).unwrap();
    status_with(
        "Nook does not try again to drop the task for the label \"nook: wontfix\", but `nook \
         task drop 1` drops it",
    );
    terminal.wait_for_text(LONG, "Nook does not try it again, but you can drop it");
    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[test]
fn requested_changes_are_made_in_a_conversation_and_pushed_until_the_merge() {
    let fixture = Fixture::new();
    let (_stop, terminal) = fixture.open();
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
    assert_eq!(fixture.task().state, TaskState::Merged);
}
