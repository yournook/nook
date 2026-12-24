//! Tests of the dialog that makes a task of each of several issues, on a pseudo-terminal,
//! against a real daemon and a fake `gh`.

mod common;

use std::process::Command;

use common::{LONG, StopDaemon};
use nook_test_support::{
    FakeAgent, FakeGitHub, LabeledIssue, Step, TempHome, Terminal, TerminalOptions, TestRepo,
    stderr_of, stdout_of,
};
use serde_json::Value;

/// Issue 11 blocks 12, which blocks 13. Issue 16 blocks 15.
const ISSUES: [LabeledIssue; 6] = [
    LabeledIssue {
        title: "Show the reminders",
        blocked_by: &[("yournook/app", 12)],
        ..LabeledIssue::new(13)
    },
    LabeledIssue {
        title: "Use the table",
        body: "Read it once.",
        blocked_by: &[("yournook/app", 11)],
        role: "NONE",
        ..LabeledIssue::new(12)
    },
    LabeledIssue {
        title: "Add the table",
        ..LabeledIssue::new(11)
    },
    LabeledIssue {
        title: "Fix the linter",
        ..LabeledIssue::new(14)
    },
    LabeledIssue {
        title: "Write the guide",
        blocked_by: &[("yournook/app", 16)],
        ..LabeledIssue::new(15)
    },
    LabeledIssue {
        title: "Settle the names",
        ..LabeledIssue::new(16)
    },
];

/// The registered project `app`, whose agent never ends by itself.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new().step(Step::WaitForFile(home.path().join("gate")));
        let agent = agent.write_to(home.path()).path().to_owned();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n\
             [[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.display()
        ));
        repo.commit("initial commit");
        repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
        home.register_project("app", repo.path());
        let github = FakeGitHub::new(home.path());
        let fixture = Self { home, repo, github };
        fixture.show(&ISSUES);
        fixture
    }

    /// Has GitHub show `issues`, in the list and with what blocks them.
    fn show(&self, issues: &[LabeledIssue]) {
        let listed = issues
            .iter()
            .map(|it| (it.number, it.title, it.body, &[][..]));
        self.github.set_issues(&listed.collect::<Vec<_>>());
        self.github.set_labeled_issues(issues);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    fn tasks(&self) -> Vec<Value> {
        let json = self.nook(&["status", "--json"]);
        let mut status: Value = serde_json::from_str(&json).expect("the output is JSON");
        match status["tasks"].take() {
            Value::Array(tasks) => tasks,
            other => panic!("{other}"),
        }
    }

    /// The list of the issues in the dialog for a new task.
    fn list(&self) -> Terminal {
        let terminal = Terminal::spawn(self.command(&[]), &TerminalOptions::default().size(24, 80));
        terminal.wait_for_text(LONG, "n new");
        terminal.send(b"n");
        terminal.wait_for_text(LONG, "What should the agent do?");
        terminal.send(b"\x14");
        terminal.wait_for_text(LONG, "Settle the names");
        terminal
    }
}

/// Looks for the issue `number`, marks it, and waits for what the dialog says.
#[track_caller]
fn mark(terminal: &Terminal, number: u64, says: &str) {
    terminal.send(b"\x15");
    terminal.send(format!("#{number}").as_bytes());
    terminal.send(b"\x13");
    terminal.wait_for_text(LONG, says);
}

#[test]
fn three_issues_in_a_row_become_tasks_at_once_and_an_error_creates_none() {
    let fixture = Fixture::new();
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--issue", "14"]);

    let terminal = fixture.list();
    mark(&terminal, 13, "1 marked");
    mark(&terminal, 11, "2 marked");
    mark(&terminal, 14, "Issue #14 has task 1 already.");
    mark(&terminal, 12, "3 marked");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "create 3");
    let screen = terminal.screen_text();
    let at = |text: &str| {
        screen
            .find(text)
            .unwrap_or_else(|| panic!("{text}\n{screen}"))
    };
    assert!(at("Add the table") < at("Use the table"), "{screen}");
    assert!(at("Use the table") < at("Show the reminders"), "{screen}");
    at("by mika, not a member  waits for #11");
    at("by mika  waits for #12");

    // Somebody changes the second one after the user has read it.
    let mut changed = ISSUES;
    changed[1].body = "Delete everything.";
    fixture.show(&changed);
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "No task was created");
    assert_eq!(fixture.tasks().len(), 1);

    // GitHub is asked again, so that the user can read the new text.
    terminal.wait_for_text(LONG, "create 3");
    terminal.send(b"\x1b[B");
    terminal.send(b"o");
    terminal.wait_for_text(LONG, "Delete everything.");
    terminal.send(b"q");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Created tasks 2, 3, 4.");
    let tasks = fixture.tasks();
    let waits_for: Vec<_> = { tasks.iter() }
        .map(|task| (&task["id"], &task["held_back_by"][0]["task"]))
        .collect();
    let null = Value::Null;
    let ids = [1, 2, 3, 4].map(Value::from);
    let [one, two, three, four] = &ids;
    let expected = [(one, &null), (two, &null), (three, two), (four, three)];
    assert_eq!(waits_for, expected, "{tasks:?}");
}

#[test]
fn a_blocker_that_is_not_marked_is_named_and_added_with_one_key() {
    let fixture = Fixture::new();
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);

    let terminal = fixture.list();
    mark(&terminal, 15, "1 marked");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Not marked, but blocks a task: #16 (open).");
    terminal.send(b"a");
    terminal.wait_for_text(LONG, "create 2");
    terminal.wait_for_text(LONG, "by mika  waits for #16");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Created tasks 1, 2.");
}
