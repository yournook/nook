//! Tests of pushing a task and opening its pull request in the terminal UI, against a
//! real daemon, a fake agent, and a GitHub that is a directory.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_core::event::{CommitRecorded, Event, PullRequest};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{
    FakeAgent, FakeGitHub, TempHome, Terminal, TerminalOptions, TestRepo, git, wait_until,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

const TITLE: &str = "Open a pull request for task 1?";

/// A line of the dialog that is there once GitHub has answered.
const INTO: &str = "into      main";

/// The registered project `app`, whose `origin` is on the fake GitHub, with an agent
/// that changes one file.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = FakeAgent::new().write("added", "x\n").write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
        let remote = github.repository();
        repo.git(&["push", "-q", remote.to_str().unwrap(), "main"]);
        repo.git(&["update-ref", "refs/remotes/origin/main", "main"]);
        fs::remove_file(home.path().join("github/pushes")).unwrap();
        fs::remove_file(home.path().join("github/push-arrived")).unwrap();
        home.register_project("app", repo.path());
        Self { home, repo, github }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("the output is UTF-8")
    }

    /// Starts the daemon and lets task 1 pass.
    fn passed(&self) -> StopDaemon<'_> {
        self.nook(&["daemon", "start"]);
        let stop = StopDaemon(&self.home);
        self.nook(&["run", "Add the file\n\nIt is \"empty\"."]);
        wait_until(LONG, || {
            let task = self.store().task(id()).unwrap();
            if task.state == TaskState::Passed {
                Ok(())
            } else {
                Err(task.reason)
            }
        });
        stop
    }

    /// The terminal UI, once it shows task 1.
    fn terminal(&self) -> Terminal {
        // 22 columns more than the board needs, for the list of projects beside it.
        let size = TerminalOptions::default().size(40, 154);
        let terminal = Terminal::spawn(self.command(&[]), &size);
        terminal.wait_for_text(LONG, "Add the file");
        terminal
    }

    fn store(&self) -> EventStore {
        let nook = NookDir::new(self.home.nook_dir());
        EventStore::open(&nook, &"app".parse().unwrap()).expect("the store should open")
    }

    /// The commit that the gates ran on.
    fn checked(&self) -> String {
        self.store().task(id()).unwrap().commit.unwrap()
    }

    fn recorded(&self) -> Vec<PullRequest> {
        let events = self.store().events(id()).unwrap().into_iter();
        let pull_requests = events.filter_map(|recorded| match recorded.event {
            Event::PullRequestRecorded(pull_request) => Some(pull_request),
            _ => None,
        });
        pull_requests.collect()
    }

    /// Commits to the branch of the task in its worktree.
    fn commit_to_the_branch(&self) -> String {
        let worktree = self.store().task(id()).unwrap().worktree;
        fs::write(worktree.join("later"), "y\n").unwrap();
        git(&worktree, &["add", "-A"]);
        git(&worktree, &["commit", "-q", "-m", "Later"]);
        git(&worktree, &["rev-parse", "HEAD"])
    }

    /// Nothing has reached GitHub, and the task is as it was.
    #[track_caller]
    fn assert_nothing_happened(&self) {
        assert_eq!(self.github.pushes(), Vec::<String>::new());
        assert_eq!(self.github.pull_requests(), Vec::<String>::new());
        assert_eq!(self.recorded(), []);
        assert_eq!(self.store().task(id()).unwrap().state, TaskState::Passed);
    }
}

fn id() -> TaskId {
    TaskId::new(1).unwrap()
}

/// Opens the dialog and waits for what GitHub says.
#[track_caller]
fn open(terminal: &Terminal, says: &str) -> String {
    terminal.send(b"p");
    terminal.wait_for_text(LONG, says);
    terminal.screen_text()
}

#[track_caller]
fn confirm(terminal: &Terminal, says: &str) {
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, says);
}

#[test]
fn a_confirmed_task_is_pushed_and_gets_a_pull_request() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();

    open(&terminal, INTO);
    for line in [
        TITLE,
        "push      nook/1 to yournook/app, 1 commit",
        "It is \"empty\".",
        "- gates: ✓ test",
        "- approved: nothing needed a person",
        "[ ] Open it as a draft",
    ] {
        terminal.wait_for_text(LONG, line);
    }
    assert!(!fixture.github.a_push_arrived());
    terminal.send(b" again");
    confirm(&terminal, "Task 1 is in pull request #1.");

    let commit = fixture.checked();
    assert_eq!(fixture.github.branch("nook/1"), Some(commit.clone()));
    let url = "https://github.com/yournook/app/pull/1";
    let expected = PullRequest {
        number: 1,
        url: url.to_owned(),
        title: "Add the file again".to_owned(),
        commit,
    };
    assert_eq!(fixture.recorded(), [expected]);
    let requests = fixture.github.pull_requests();
    let request: Value = serde_json::from_str(&requests[0]).unwrap();
    let body = "Add the file\n\nIt is \"empty\".\n\nChecked by Nook:\n\n\
                - gates: ✓ test\n- approved: nothing needed a person\n";
    let expected = json!({
        "title": "Add the file again",
        "head": "nook/1",
        "base": "main",
        "body": body,
        "draft": false,
    });
    assert_eq!(request, expected);
    assert_eq!(requests.len(), 1);

    terminal.wait_for_text(LONG, "✓PR");
    assert!(fixture.nook(&["status", "1"]).contains(url));
    terminal.send(b"p");
    terminal.wait_for_text(LONG, "Pull request #1 already has every commit of task 1");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "#1 Add the file again");
}

#[test]
fn a_cancelled_dialog_reaches_nothing() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();

    open(&terminal, INTO);
    terminal.send(b"\x1b");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains(TITLE)).then_some(())
    });

    assert!(!fixture.github.a_push_arrived());
    fixture.assert_nothing_happened();
}

#[test]
fn after_a_push_without_a_pull_request_a_second_try_opens_one_and_pushes_nothing() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();
    fixture.github.refuse(Some("No"));

    open(&terminal, INTO);
    confirm(
        &terminal,
        "nook/1 was pushed, but no pull request was opened",
    );
    terminal.wait_for_text(LONG, "(HTTP 422) No");
    assert_eq!(fixture.recorded(), []);
    assert!(fixture.github.branch("nook/1").is_some());

    fixture.github.refuse(None);
    terminal.wait_for_text(LONG, "which has every commit already");
    confirm(&terminal, "Task 1 is in pull request #1.");

    assert_eq!(fixture.github.pushes().len(), 1);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    assert_eq!(fixture.recorded().len(), 1);
}

#[test]
fn a_rejected_push_is_not_forced_and_the_dialog_says_why() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    // Another commit on a branch of the same name, with settings that ask to force.
    let remote = fixture.github.repository();
    let tree = git(&remote, &["rev-parse", "main^{tree}"]);
    let other = git(
        &remote,
        &["commit-tree", &tree, "-p", "main", "-m", "Other"],
    );
    git(&remote, &["update-ref", "refs/heads/nook/1", &other]);
    let forced = "+refs/heads/*:refs/heads/*";
    fixture.repo.git(&["config", "remote.origin.push", forced]);
    fixture.repo.git(&["config", "push.followTags", "true"]);
    let terminal = fixture.terminal();

    open(&terminal, INTO);
    confirm(
        &terminal,
        "nook/1 was not pushed, and nothing was forced: [rejected]",
    );

    assert_eq!(fixture.github.branch("nook/1"), Some(other.clone()));
    fixture.assert_nothing_happened();

    // Git does not push a single branch to a mirror, which it would force.
    fixture
        .repo
        .git(&["config", "remote.origin.mirror", "true"]);
    terminal.wait_for_text(LONG, INTO);
    confirm(&terminal, "mirror");
    assert_eq!(fixture.github.branch("nook/1"), Some(other));
    fixture.assert_nothing_happened();
}

#[test]
fn a_commit_that_the_gates_did_not_see_is_not_pushed() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();

    open(&terminal, INTO);
    fixture.commit_to_the_branch();
    confirm(&terminal, "so the task was not pushed");
    fixture.assert_nothing_happened();

    terminal.send(b"\x1b");
    open(&terminal, "try again");
    let screen = terminal.screen_text();
    assert!(screen.contains("so the task was not pushed"), "{screen}");
    fixture.assert_nothing_happened();
}

#[test]
fn what_is_missing_is_shown_and_enter_tries_again() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();
    let origin = |url: &str| fixture.repo.git(&["remote", "set-url", "origin", url]);

    fixture.github.log_out(true);
    let screen = open(&terminal, "try again");
    assert!(screen.contains("gh auth login"), "{screen}");
    assert!(screen.contains("Nothing was pushed."), "{screen}");
    fixture.github.log_out(false);
    confirm(&terminal, INTO);
    terminal.send(b"\x1b");

    for (url, says) in [
        ("https://me:secret@gitlab.com/a/b.git", "not on github.com"),
        (
            "https://github.com/yournook/other",
            "no repository yournook/other",
        ),
    ] {
        origin(url);
        let screen = open(&terminal, says);
        assert!(!screen.contains("secret"), "{screen}");
        terminal.send(b"\x1b");
    }
    fixture.repo.git(&["remote", "remove", "origin"]);
    open(&terminal, "The repository has no remote \"origin\"");
    terminal.send(b"\x1b");
    fs::remove_file(fixture.home.path().join("github/bin/gh")).unwrap();
    fixture
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    fixture.assert_nothing_happened();

    // The rest of Nook needs none of it.
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Drop task 1?");
    confirm(&terminal, "Dropped task 1.");
}

#[test]
fn a_daemon_that_ends_during_the_push_leaves_no_pull_request_that_does_not_exist() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();
    fixture.github.hold_pushes(true);
    open(&terminal, INTO);
    terminal.send(b"\r");
    wait_until(LONG, || {
        fixture
            .github
            .a_push_arrived()
            .then_some(())
            .ok_or("no push")
    });

    let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");
    kill_process(daemon, Signal::KILL).expect("the daemon is killed");
    wait_until(LONG, || {
        (!is_alive(daemon)).then_some(()).ok_or("it is alive")
    });
    fixture.nook(&["daemon", "start"]);

    assert_eq!(fixture.recorded(), []);
    let details: Value = serde_json::from_str(&fixture.nook(&["status", "1", "--json"])).unwrap();
    assert_eq!(details["task"]["state"], "passed");
    assert_eq!(details["task"]["pull_request"], Value::Null);
    assert_eq!(fixture.github.pull_requests(), Vec::<String>::new());

    fixture.github.hold_pushes(false);
    wait_until(LONG, || {
        fixture.github.branch("nook/1").ok_or("the push goes on")
    });
    let terminal = fixture.terminal();
    open(&terminal, INTO);
    confirm(&terminal, "Task 1 is in pull request #1.");
    assert_eq!(fixture.github.pushes().len(), 1);
    assert_eq!(fixture.github.pull_requests().len(), 1);
}

#[test]
fn a_project_is_not_removed_while_a_task_is_being_pushed() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();
    fixture.github.hold_pushes(true);
    open(&terminal, INTO);
    terminal.send(b"\r");
    wait_until(LONG, || {
        fixture
            .github
            .a_push_arrived()
            .then_some(())
            .ok_or("no push")
    });
    let registry = || fs::read(fixture.home.nook_dir().join("projects.toml")).unwrap();
    let before = registry();

    let output = fixture
        .command(&["project", "remove"])
        .output()
        .expect("nook should run");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("task 1 is being pushed"), "{stderr}");
    assert_eq!(registry(), before);

    fixture.github.hold_pushes(false);
    // The push is over when the pull request is recorded, and the daemon stops
    // counting it a moment later.
    wait_until(LONG, || {
        let output = fixture.command(&["project", "remove"]).output().unwrap();
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned())
        }
    });
    assert_eq!(fixture.recorded().len(), 1);
    assert_ne!(registry(), before);
}

#[test]
fn a_project_is_not_removed_from_the_list_while_a_task_is_being_pushed() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let mut terminal = fixture.terminal();
    fixture.github.hold_pushes(true);
    open(&terminal, INTO);
    terminal.send(b"\r");
    wait_until(LONG, || {
        fixture
            .github
            .a_push_arrived()
            .then_some(())
            .ok_or("no push")
    });
    // The dialog of the pull request is closed, and the push goes on.
    terminal.send(b"\x1b");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains(TITLE)).then_some(())
    });
    let registry = || fs::read(fixture.home.nook_dir().join("projects.toml")).unwrap();
    let before = registry();

    terminal.send(b"w");
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Remove app from nook");
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "task 1 is being pushed");
    let screen = terminal.screen_text();
    assert!(screen.contains("Remove app from nook"), "{screen}");
    assert_eq!(registry(), before);

    // Nothing is lost: the push ends, and the task has its pull request.
    terminal.send(b"\x1b");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("Remove app from nook")).then_some(())
    });
    fixture.github.hold_pushes(false);
    terminal.wait_for_text(LONG, "Task 1 is in pull request #1.");
    assert!(fixture.github.branch("nook/1").is_some());
    assert_eq!(registry(), before);
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "Press q again to leave nook.");
    terminal.send(b"q");
    assert!(terminal.wait_for_exit(LONG).success());
}

#[test]
fn later_commits_go_to_the_same_pull_request() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();
    open(&terminal, INTO);
    confirm(&terminal, "Task 1 is in pull request #1.");

    // What another run of the task will record.
    let commit = fixture.commit_to_the_branch();
    let recorded = CommitRecorded {
        commit: commit.clone(),
        created: false,
    };
    fixture.store().record_commit(id(), recorded).unwrap();
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "PR #1 lacks the last commit");
    open(&terminal, "Push task 1 to pull request #1?");
    terminal.wait_for_text(LONG, "push      nook/1 to yournook/app, 1 commit");
    terminal.wait_for_text(LONG, "into      #1 Add the file");
    confirm(&terminal, "Task 1 is in pull request #1.");

    assert_eq!(fixture.github.branch("nook/1"), Some(commit.clone()));
    assert_eq!(fixture.github.pull_requests().len(), 1);
    let recorded = fixture.recorded();
    assert_eq!(recorded.last().unwrap().commit, commit);
    assert_eq!(recorded.len(), 2);
}
