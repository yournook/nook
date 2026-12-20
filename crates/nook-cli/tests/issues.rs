//! Tests of starting a task from an issue on GitHub in the terminal UI, against a real
//! daemon, a fake agent, and a GitHub that is a directory.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_core::issue::Issue;
use nook_core::note::FORM;
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{
    AgentScript, FakeAgent, FakeGitHub, Step, TempHome, Terminal, TerminalOptions, TestRepo,
    wait_until, write_executable,
};
use serde_json::Value;

/// `ctrl+t`, which goes to the other tab of the dialog for a new task.
const OTHER_TAB: &[u8] = b"\x14";

/// The registered project `app`, whose `origin` is on the fake GitHub. Its agent gets
/// the prompt with nothing before it.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
    agent: AgentScript,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = FakeAgent::new()
            .step(Step::RecordArgs)
            .write("added", "x\n")
            .write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
        home.register_project("app", repo.path());
        let fixture = Self {
            home,
            repo,
            github,
            agent,
        };
        let opened = fixture.home.path().join("opened");
        let browser = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", opened.display());
        fs::create_dir(fixture.home.path().join("browser")).unwrap();
        for name in ["open", "xdg-open"] {
            write_executable(&fixture.home.path().join("browser").join(name), &browser);
        }
        fixture
    }

    fn command(&self, args: &[&str]) -> Command {
        let browser = self.home.path().join("browser");
        let path = std::env::var("PATH").unwrap();
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .env("PATH", format!("{}:{path}", browser.display()))
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("the output is UTF-8")
    }

    /// The terminal UI with the dialog for a new task.
    fn new_task(&self) -> Terminal {
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(self.command(&[]), &size);
        terminal.wait_for_text(LONG, "No open tasks.");
        terminal.send(b"n");
        terminal.wait_for_text(LONG, "What should the agent do?");
        terminal
    }

    fn store(&self) -> EventStore {
        let nook = NookDir::new(self.home.nook_dir());
        EventStore::open(&nook, &"app".parse().unwrap()).expect("the store should open")
    }

    /// Waits until task 1 has passed. The only argument of the agent is returned, without
    /// what nook adds to every prompt.
    #[track_caller]
    fn passed(&self) -> String {
        wait_until(LONG, || match self.store().task(id()) {
            Ok(task) if task.state == TaskState::Passed => Ok(()),
            Ok(task) => Err(task.reason),
            Err(error) => Err(error.to_string()),
        });
        let mut args = self.agent.args();
        assert_eq!(args.len(), 1, "{args:?}");
        let whole = args.remove(0);
        let prompt = whole.strip_suffix(&format!("\n\n{FORM}"));
        prompt.expect("nook adds how to leave a note").to_owned()
    }
}

fn id() -> TaskId {
    TaskId::new(1).unwrap()
}

#[test]
fn a_task_keeps_the_issue_that_it_was_started_from_and_its_pull_request_closes_it() {
    let fixture = Fixture::new();
    let text = "It has no limit.\r\n\r\nSee @someone, fixes #7.";
    fixture.github.set_issues(&[
        (61, "Search ignores accents", "", &["bug"]),
        (52, "Limit the login", text, &["security"]),
    ]);
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.new_task();

    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, "#61   Search ignores accents");
    assert!(
        !terminal
            .screen_text()
            .contains("A pull request is no issue")
    );
    terminal.send(b"SECUR");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("#61")).then_some(())
    });
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "New task for issue #52");
    terminal.send(b" Keep it short.");
    terminal.wait_for_text(LONG, "fixes #7. Keep it short.");
    terminal.wait_for_text(LONG, "branch   limit-the-login ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Created task 1 on limit-the-login.");
    let task = fixture.store().task(id()).unwrap();
    assert_eq!(task.branch, "limit-the-login");
    assert!(task.worktree.ends_with("limit-the-login"), "{task:?}");

    let clean = "It has no limit.\n\nSee @someone, fixes #7.";
    let whole = format!("Limit the login\n\n{clean} Keep it short.");
    assert_eq!(fixture.passed(), whole);

    // The issue changes, and the task does not.
    fixture
        .github
        .set_issues(&[(52, "Something else", "Other text", &[])]);
    let issue = Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: "Limit the login".to_owned(),
        body: clean.to_owned(),
    };
    assert_eq!(fixture.store().task(id()).unwrap().issue, Some(issue));
    assert!(
        fixture
            .nook(&["status", "1"])
            .contains("#52 Limit the login")
    );
    // The terminal UI hears of the state later than the store has it, and refuses the
    // keys until then.
    terminal.wait_for_text(LONG, "✓ 1 ");
    terminal.send(b"o");
    terminal.wait_for_text(LONG, "asked  from GitHub");
    terminal.wait_for_text(LONG, "│ the prompt ");
    terminal.wait_for_text(LONG, "│ See @someone, fixes #7. Keep it short. ");
    let screen = terminal.screen_text();
    assert!(!screen.contains("Something else"), "{screen}");
    // The agent got nothing but the prompt and how to leave a note.
    assert!(
        screen.contains("Nook added text after the prompt"),
        "{screen}"
    );

    terminal.send(b"O");
    wait_until(LONG, || {
        let opened = fs::read_to_string(fixture.home.path().join("opened"));
        match opened.as_deref() {
            Ok("https://github.com/yournook/app/issues/52\n") => Ok(()),
            other => Err(format!("{other:?}")),
        }
    });

    terminal.send(b"p");
    terminal.wait_for_text(LONG, "into      main");
    terminal.wait_for_text(LONG, "Closes #52.");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Task 1 is in pull request #1.");
    let requests = fixture.github.pull_requests();
    let request: Value = serde_json::from_str(&requests[0]).unwrap();
    // What others wrote in the issue is not repeated.
    let body = "Closes #52.\n\nKeep it short.\n\nChecked by Nook:\n\n\
                - gates: ✓ test\n- approved: nothing needed a person\n";
    assert_eq!(request["body"], body);
    assert_eq!(request["title"], "Limit the login");
}

#[test]
fn an_issue_like_an_option_with_escape_sequences_arrives_as_one_text() {
    let fixture = Fixture::new();
    let text = "--model x\n\u{1b}[2J\u{1b}]0;title\u{7}{prompt} $(touch pwned)\n\"args\" = []";
    let issue = (3, "--dangerously-skip\u{1b}[31m", text, &["a\u{1b}[H"][..]);
    fixture.github.set_issues(&[issue]);
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.new_task();

    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, "#3    --dangerously-skip");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Issue #3: --dangerously-skip");
    let screen = terminal.screen_text();
    for intact in ["nook app", "New task for issue #3", "\"args\" = []"] {
        assert!(screen.contains(intact), "no {intact:?} on:\n{screen}");
    }
    // The user changes the name of the branch.
    terminal.send(b"\t\t\t-x");
    terminal.wait_for_text(LONG, "branch   dangerously-skip-x ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Created task 1 on dangerously-skip-x.");
    let task = fixture.store().task(id()).unwrap();
    assert_eq!(task.branch, "dangerously-skip-x");
    assert!(task.worktree.ends_with("dangerously-skip-x"), "{task:?}");

    assert_eq!(
        fixture.passed(),
        "Issue #3: --dangerously-skip\n\n--model x\n{prompt} $(touch pwned)\n\"args\" = []"
    );
}

/// The other tab starts a task, whatever `set_up` does to GitHub.
#[track_caller]
fn the_other_tab_works(set_up: impl FnOnce(&Fixture), says: &str) {
    let fixture = Fixture::new();
    set_up(&fixture);
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.new_task();

    terminal.send(b"My own");
    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, says);
    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, "My own");
    terminal.send(b" task\r");
    terminal.wait_for_text(LONG, "Created task 1 on nook/1.");

    assert_eq!(fixture.passed(), "My own task");
    assert_eq!(fixture.store().task(id()).unwrap().issue, None);
}

#[test]
fn without_an_open_issue_the_other_tab_starts_a_task() {
    let none = |fixture: &Fixture| fixture.github.set_issues(&[]);
    the_other_tab_works(none, "The repository has no open issue.");
}

#[test]
fn without_access_to_github_the_other_tab_starts_a_task() {
    the_other_tab_works(|fixture| fixture.github.log_out(true), "gh auth login");
}

#[test]
fn with_500_open_issues_the_other_tab_starts_a_task() {
    let many = |fixture: &Fixture| {
        let titles: Vec<String> = (1..=500).map(|number| format!("Title {number}.")).collect();
        let newest_first = (1..=500).rev().zip(titles.iter().rev());
        let issues: Vec<(u64, &str, &str, &[&str])> = newest_first
            .map(|(number, title)| (number, title.as_str(), "", &[][..]))
            .collect();
        fixture.github.set_issues(&issues);
    };
    the_other_tab_works(many, "↓ 490 more");
}
