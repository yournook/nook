//! Tests of pushing a task and opening its pull request, when the user asks for it in the
//! terminal UI or with `nook task pr`, and when Nook does it on its own, against a real
//! daemon, a fake agent, and a GitHub that is a directory.

mod common;

use std::fs;
use std::process::Command;

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_core::event::{CommitRecorded, Event, PullRequest};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{
    FakeAgent, FakeGitHub, FakeJob, Step, TempHome, Terminal, TerminalOptions, TestRepo, git,
    wait_until, write_executable,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

const TITLE: &str = "Open a pull request for task 1?";

/// A line of the dialog that is there once GitHub has answered.
const INTO: &str = "into      main";

/// Why something cannot be done during a push.
const PUSHED_NOW: &str = "task 1 is being pushed; try again when that is over";

/// The registered project `app`, whose `origin` is on the fake GitHub, with an agent
/// that changes one file.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
}

impl Fixture {
    /// Nothing is pushed until the user asks.
    fn new() -> Self {
        Self::with("[pull_request]\nauto = false\n")
    }

    /// Nook pushes a task that has passed.
    fn automatic() -> Self {
        Self::with("")
    }

    /// With more `settings` in the `nook.toml` of the repository.
    fn with(settings: &str) -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = FakeAgent::new().write("added", "x\n").write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n{settings}",
            agent.path().display()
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
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("the output is UTF-8")
    }

    /// Runs a command that fails and prints no result, and returns why.
    #[track_caller]
    fn refused(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert_eq!(output.stdout, b"", "{args:?}");
        String::from_utf8(output.stderr).expect("the reason is UTF-8")
    }

    /// Starts the daemon and lets task 1 pass.
    fn passed(&self) -> StopDaemon<'_> {
        let stop = self.started();
        self.wait_for_state(TaskState::Passed);
        stop
    }

    /// Starts the daemon and task 1.
    fn started(&self) -> StopDaemon<'_> {
        self.nook(&["daemon", "start"]);
        let stop = StopDaemon(&self.home);
        self.nook(&["run", "Add the file\n\nIt is \"empty\"."]);
        stop
    }

    #[track_caller]
    fn wait_for_state(&self, state: TaskState) {
        wait_until(LONG, || {
            let task = self.store().task(id()).unwrap();
            (task.state == state).then_some(()).ok_or(task.reason)
        });
    }

    /// Waits until task 1 is in a pull request with the commit that was checked.
    #[track_caller]
    fn wait_for_pull_request(&self) -> PullRequest {
        wait_until(LONG, || {
            let task = self.store().task(id()).unwrap();
            let has_it = |open: &PullRequest| Some(&open.commit) == task.commit.as_ref();
            match task.pull_request {
                Some(open) if task.state == TaskState::Passed && has_it(&open) => Ok(open),
                _ => Err(format!("{:?}", (task.reason, task.push_failed))),
            }
        })
    }

    /// Waits until Nook has given up pushing task 1, and returns why.
    #[track_caller]
    fn wait_for_failure(&self) -> String {
        wait_until(LONG, || {
            let task = self.store().task(id()).unwrap();
            let failed = task.push_failed.filter(|_| task.state == TaskState::Passed);
            failed.map(|failed| failed.detail).ok_or(task.reason)
        })
    }

    /// Lets the agent of task 1 write something else in another run.
    fn run_again(&self) {
        let agent = FakeAgent::new().write("added", "y\n");
        let _ = agent.write_to(self.home.path());
        self.nook(&["task", "drop", "1"]);
        self.nook(&["task", "retry", "1"]);
    }

    fn kill_daemon(&self) {
        let daemon = pid_in_lock(&self.home).expect("the daemon runs");
        kill_process(daemon, Signal::KILL).expect("the daemon is killed");
        wait_until(LONG, || {
            (!is_alive(daemon)).then_some(()).ok_or("it is alive")
        });
    }

    fn wait_for_push(&self) {
        wait_until(LONG, || {
            self.github.a_push_arrived().then_some(()).ok_or("no push")
        });
    }

    /// A commit on GitHub, on a branch with the name of the one of task 1.
    fn take_the_branch(&self) -> String {
        let remote = self.github.repository();
        let tree = git(&remote, &["rev-parse", "main^{tree}"]);
        let args = ["commit-tree", &tree, "-p", "main", "-m", "Other"];
        let other = git(&remote, &args);
        git(&remote, &["update-ref", "refs/heads/nook/1", &other]);
        other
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

impl Fixture {
    /// Lets task 1 pass and get pull request 1, whose only check has ended as `check`.
    /// Nook has heard of that from GitHub.
    fn with_checked_pull_request(&self, check: &str) -> StopDaemon<'_> {
        let stop = self.passed();
        self.nook(&["task", "pr", "1"]);
        self.github.set_checks(1, &[("test", Some(check))]);
        // It asks GitHub first, and is refused because it names no pull request.
        self.refused(&["task", "merge", "1"]);
        stop
    }

    /// Whether GitHub has merged nothing, and the task is still there.
    #[track_caller]
    fn assert_nothing_merged(&self) {
        assert_eq!(self.github.merges(), Vec::<Value>::new());
        assert_eq!(self.store().task(id()).unwrap().state, TaskState::Passed);
    }

    #[track_caller]
    fn assert_merged(&self, commit: &str, method: &str) {
        let merged = json!({ "sha": commit, "merge_method": method });
        assert_eq!(self.github.merges(), [merged]);
        assert_eq!(self.store().task(id()).unwrap().state, TaskState::Merged);
    }
}

/// Protects `docs/security-model.md#what-nook-protects`, "Nook never merges on its own."
#[test]
fn a_key_and_enter_merge_only_after_the_confirmation_and_the_task_closes() {
    let fixture = Fixture::new();
    let _stop = fixture.with_checked_pull_request("SUCCESS");
    let commit = fixture.checked();
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "ready to merge");

    let question = "Merge pull request #1?";
    terminal.send(b"m");
    terminal.wait_for_text(LONG, "✓ 1 check passed");
    terminal.wait_for_text(LONG, question);
    terminal.esc_until_gone(LONG, question);
    fixture.assert_nothing_merged();

    terminal.send(b"m");
    terminal.wait_for_text(LONG, "✓ 1 check passed");
    fixture.assert_nothing_merged();
    confirm(&terminal, "Merged and closed task 1.");
    fixture.assert_merged(&commit, "merge");
}

#[test]
fn a_pull_request_closed_with_a_reason_has_it_as_a_comment_and_the_task_needs_the_user() {
    let fixture = Fixture::new();
    let _stop = fixture.with_checked_pull_request("SUCCESS");
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "ready to merge");

    terminal.send(b"X");
    terminal.wait_for_text(LONG, "Close pull request #1");
    terminal.send(b"Too big");
    terminal.wait_for_text(LONG, "Too big");
    confirm(&terminal, "Closed the pull request of task 1.");

    terminal.wait_for_text(LONG, "PR #1 was closed without a merge");
    terminal.wait_for_text(LONG, "1 need you");
    assert_eq!(fixture.github.comments(1), ["Too big"]);
    fixture.assert_nothing_merged();
}

/// Protects `docs/security-model.md#what-nook-protects`, "Nook never merges on its own."
#[test]
fn the_merge_command_needs_no_terminal_and_has_to_name_the_pull_request() {
    let fixture = Fixture::new();
    let _stop = fixture.with_checked_pull_request("SUCCESS");
    let commit = fixture.checked();
    fixture.github.allow_merges([true, true, false], "SQUASH");

    for (args, says) in [
        (
            &["task", "merge", "1"][..],
            "nothing was merged: name the pull request with `--pr 1` to merge #1 \
             \"Add the file\" into main",
        ),
        (
            &["task", "merge", "1", "--pr", "2"],
            "nothing was merged: the pull request of task 1 is #1 and not #2",
        ),
        (
            &["task", "merge", "1", "--pr", "1", "--method", "rebase"],
            "nothing was merged: the repository does not allow rebase, but squash, merge",
        ),
    ] {
        let why = fixture.refused(args);
        assert!(why.contains(says), "{why}");
        fixture.assert_nothing_merged();
    }

    let printed = fixture.nook(&["task", "merge", "1", "--pr", "1"]);

    let expected = format!(
        "\
repository    yournook/app
pull request  #1 Add the file
into          main
commit        {commit}
checks        ✓ 1 check passed
review        none yet
method        squash

merged pull request #1 and closed task 1
"
    );
    assert_eq!(printed, expected);
    fixture.assert_merged(&commit, "squash");
}

#[test]
fn the_merge_command_takes_another_way_that_the_repository_allows() {
    let fixture = Fixture::new();
    let _stop = fixture.with_checked_pull_request("SUCCESS");
    let commit = fixture.checked();

    let args = ["task", "merge", "1", "--pr", "1", "--method", "rebase"];
    let printed = fixture.nook(&args);

    assert!(printed.contains("\nmethod        rebase\n"), "{printed}");
    fixture.assert_merged(&commit, "rebase");
}

/// Protects `docs/security-model.md#what-nook-protects`, "Nook never merges on its own."
#[test]
fn a_failed_check_stops_the_merge_command_and_the_key() {
    let fixture = Fixture::new();
    let _stop = fixture.with_checked_pull_request("FAILURE");

    let why = fixture.refused(&["task", "merge", "1", "--pr", "1"]);
    let says = "pull request #1 cannot be merged now: CI failed: test";
    assert!(why.contains(says), "{why}");

    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "PR #1 CI failed: test");
    terminal.send(b"m");
    terminal.wait_for_text(
        LONG,
        "Pull request #1 cannot be merged now: CI failed: test",
    );
    fixture.assert_nothing_merged();
}

#[test]
fn a_check_that_was_cut_off_runs_again_from_the_command_line_and_with_a_key() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    fixture.nook(&["task", "pr", "1"]);
    let github = &fixture.github;
    let failure = Some("FAILURE");
    let first = [
        FakeJob::cut_off(100, 1, "test"),
        FakeJob::failed(101, 1, "judge"),
    ];
    github.set_run(1, true, &first);
    github.set_checks_of_jobs(1, &[(100, "test", failure), (101, "judge", failure)]);

    let printed = fixture.nook(&["task", "rerun-ci", "1"]);
    assert_eq!(printed, "GitHub runs again for task 1: test, judge\n");
    assert_eq!(github.reruns(), ["1"]);
    let status = fixture.nook(&["status", "1"]);
    let again = "test was cut off, judge failed";
    assert!(status.contains("\nrun again on GitHub\n"), "{status}");
    assert!(status.contains(again), "{status}");
    let why = fixture.refused(&["task", "rerun-ci", "1"]);
    assert!(why.contains("asked to run again already"), "{why}");
    assert_eq!(github.reruns(), ["1"]);

    // It is cut off again, on the same commit.
    let second = [FakeJob::cut_off(200, 2, "test"), first[0], first[1]];
    github.set_run(1, true, &second);
    github.set_checks_of_jobs(1, &[(200, "test", failure)]);
    // It asks GitHub first.
    fixture.refused(&["task", "merge", "1", "--pr", "1"]);
    let status = fixture.nook(&["status", "1"]);
    let twice = "cut off 2 times, maybe by the code";
    assert!(status.contains(twice), "{status}");
    assert!(status.contains("\nchecks on GitHub\n"), "{status}");

    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, twice);
    terminal.send(b"c");
    terminal.wait_for_text(LONG, "Run the checks of task 1 on GitHub again?");
    assert_eq!(github.reruns(), ["1"]);
    confirm(&terminal, "GitHub runs again for task 1: test.");
    assert_eq!(github.reruns(), ["1", "1"]);
}

#[test]
fn a_commit_from_elsewhere_is_said_everywhere_and_not_merged() {
    let fixture = Fixture::new();
    let _stop = fixture.with_checked_pull_request("SUCCESS");
    let remote = fixture.github.repository();
    let tree = git(&remote, &["rev-parse", "nook/1^{tree}"]);
    let commit = ["commit-tree", &tree, "-p", "nook/1", "-m", "Theirs"];
    let theirs = git(&remote, &commit);
    git(&remote, &["update-ref", "refs/heads/nook/1", &theirs]);
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);

    let says = "ull request #1 has commits that no gate checked, \
                so merge it at https://github.com/yournook/app/pull/1";
    let why = fixture.refused(&["task", "merge", "1", "--pr", "1"]);
    assert!(why.contains(says), "{why}");

    let status = fixture.nook(&["status", "1"]);
    let facts = "
  on GitHub      has other commits, ✓ checks passed
  other commits  no gate checked them, so merge it on GitHub
";
    assert!(status.contains(facts), "{status}");

    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "PR #1 has other commits");
    terminal.send(b"m");
    terminal.wait_for_text(LONG, says);
    fixture.assert_nothing_merged();
}

#[test]
fn the_command_closes_the_pull_request_with_the_reason_as_a_comment() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let args = ["task", "close-pr", "1", "--reason", "Too big"];
    let why = fixture.refused(&args);
    assert!(why.contains("task 1 has no open pull request"), "{why}");
    fixture.nook(&["task", "pr", "1"]);

    let printed = fixture.nook(&args);

    assert_eq!(printed, "closed pull request #1 of task 1\n");
    assert_eq!(fixture.github.comments(1), ["Too big"]);
    fixture.assert_nothing_merged();
    let status = fixture.nook(&["status", "1"]);
    assert!(status.contains("was closed without a merge"), "{status}");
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
    let body = "Checked by Nook:\n\n- gates: ✓ test\n- approved: nothing needed a person\n\n\
                <details>\n<summary>Prompt</summary>\n\n\
                Add the file\n\nIt is \"empty\".\n\n</details>\n";
    let expected = json!({
        "title": "Add the file again",
        "head": "nook/1",
        "base": "main",
        "body": body,
        "draft": false,
    });
    assert_eq!(request, expected);
    assert_eq!(requests.len(), 1);

    // The fake GitHub lists no check, and two minutes have not passed.
    terminal.wait_for_text(LONG, "▸PR");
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
    terminal.esc_until_gone(LONG, TITLE);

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

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Only what passed is pushed, and never by force."
#[test]
fn a_rejected_push_is_not_forced_and_the_dialog_says_why() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    // Another commit on a branch of the same name, with settings that ask to force.
    let other = fixture.take_the_branch();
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

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Only what passed is pushed, and never by force."
#[test]
fn a_commit_that_the_gates_did_not_see_is_not_pushed() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let terminal = fixture.terminal();

    open(&terminal, INTO);
    fixture.commit_to_the_branch();
    confirm(&terminal, "so the task was not pushed");
    fixture.assert_nothing_happened();

    terminal.esc_until_gone(LONG, TITLE);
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
    terminal.esc_until_gone(LONG, TITLE);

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
        terminal.esc_until_gone(LONG, TITLE);
    }
    fixture.repo.git(&["remote", "remove", "origin"]);
    open(&terminal, "The repository has no remote \"origin\"");
    terminal.esc_until_gone(LONG, TITLE);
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
    fixture.wait_for_push();

    fixture.kill_daemon();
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
    fixture.wait_for_push();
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
    fixture.wait_for_push();
    // The dialog of the pull request is closed, and the push goes on.
    terminal.esc_until_gone(LONG, TITLE);
    let registry = || fs::read(fixture.home.nook_dir().join("projects.toml")).unwrap();
    let before = registry();

    terminal.send(b"\x10");
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Remove app from nook");
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "task 1 is being pushed");
    let screen = terminal.screen_text();
    assert!(screen.contains("Remove app from nook"), "{screen}");
    assert_eq!(registry(), before);

    // Nothing is lost: the push ends, and the task has its pull request.
    terminal.esc_until_gone(LONG, "Remove app from nook");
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
fn a_task_is_neither_dropped_nor_cleaned_while_it_is_being_pushed() {
    let fixture = Fixture::automatic();
    fixture.github.hold_pushes(true);
    let _stop = fixture.started();
    fixture.wait_for_push();

    for command in ["drop", "clean"] {
        let why = fixture.refused(&["task", command, "1"]);
        assert!(why.contains(PUSHED_NOW), "{why}");
    }
    let terminal = fixture.terminal();
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Drop task 1?");
    confirm(&terminal, PUSHED_NOW);
    let screen = terminal.screen_text();
    assert!(screen.contains("Drop task 1?"), "{screen}");
    assert_eq!(fixture.recorded(), []);

    fixture.github.hold_pushes(false);
    fixture.wait_for_pull_request();
    assert!(fixture.store().task(id()).unwrap().worktree.exists());
    // The user sees the pull request now, and may still give the task up.
    confirm(&terminal, "Dropped task 1.");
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

#[test]
fn the_command_opens_a_pull_request_without_a_terminal_and_without_input() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();

    let printed = fixture.nook(&["task", "pr", "1"]);

    let expected = "\
repository  yournook/app
branch      nook/1
commits     1
into        main
title       Add the file

text
  Checked by Nook:

  - gates: ✓ test
  - approved: nothing needed a person

  <details>
  <summary>Prompt</summary>

  Add the file

  It is \"empty\".

  </details>

https://github.com/yournook/app/pull/1
";
    assert_eq!(printed, expected);
    let commit = fixture.checked();
    assert_eq!(fixture.github.branch("nook/1"), Some(commit.clone()));
    let recorded = fixture.store().task(id()).unwrap().pull_request.unwrap();
    assert_eq!((recorded.number, recorded.commit), (1, commit));
    let requests = fixture.github.pull_requests();
    assert_eq!(requests.len(), 1);
    let request: Value = serde_json::from_str(&requests[0]).unwrap();
    assert_eq!(request["title"], "Add the file");
    assert_eq!(request["draft"], false);
}

#[test]
fn the_command_takes_a_title_and_a_draft_and_counts_the_commits_of_the_base_branch() {
    let fixture = Fixture::new();
    fs::write(fixture.repo.path().join("local"), "x\n").unwrap();
    fixture.repo.commit("a commit that GitHub does not have");
    let _stop = fixture.passed();

    let printed = fixture.nook(&["task", "pr", "1", "--title", "Another title", "--draft"]);

    let facts = "\
repository  yournook/app
branch      nook/1
commits     2, with 1 from your main that GitHub does not have
into        main, as a draft
title       Another title

";
    assert!(printed.starts_with(facts), "{printed}");
    let request: Value = serde_json::from_str(&fixture.github.pull_requests()[0]).unwrap();
    assert_eq!(request["title"], "Another title");
    assert_eq!(request["draft"], true);
}

#[test]
fn a_task_that_needs_one_that_is_not_merged_is_pushed_only_if_the_user_insists() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    let agent = FakeAgent::new().write("more", "x\n");
    let _ = agent.write_to(fixture.home.path());
    fixture.nook(&["run", "Add more", "--after", "1", "--wait"]);

    let why = fixture.refused(&["task", "pr", "2"]);

    let says = "it is too early for a pull request of task 2, so nothing was pushed: it waits for \
                the merge of task 1; open it all the same with --early";
    assert!(why.contains(says), "{why}");
    fixture.assert_nothing_happened();
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "it waits for the merge of task 1");

    let printed = fixture.nook(&["task", "pr", "2", "--early"]);

    let early = "too early   it waits for the merge of task 1\n";
    assert!(printed.contains(early), "{printed}");
    assert_eq!(fixture.github.pull_requests().len(), 1);
}

#[test]
fn the_command_prints_the_documented_json_and_nothing_if_it_fails() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    // The documented project is shown under a name other than its internal one.
    fixture.nook(&["project", "rename", "Shop API"]);
    let args = ["task", "pr", "1", "--title", "Fix the login", "--json"];

    fixture.github.refuse(Some("No"));
    let why = fixture.refused(&args);
    assert!(
        why.contains("nook/1 was pushed, but no pull request was opened"),
        "{why}"
    );

    fixture.github.refuse(None);
    let printed = fixture.nook(&args);
    let document = include_str!("../../../docs/status-json.md");
    let example = document.split("```json\n").nth(3).expect("the third one");
    let example = example.split("```").next().unwrap();
    assert_eq!(
        printed,
        example.replace("c0ffee", &fixture.checked()),
        "update docs/status-json.md#the-pull-request-of-nook-task-pr, and see \
         docs/status-json.md#version"
    );
    assert_eq!(fixture.github.pushes().len(), 1);
}

#[test]
fn the_command_pushes_the_commit_of_a_retry_to_the_same_pull_request() {
    let fixture = Fixture::new();
    let _stop = fixture.passed();
    fixture.nook(&["task", "pr", "1"]);
    let first = fixture.checked();
    fixture.run_again();
    fixture.wait_for_state(TaskState::Passed);

    let printed = fixture.nook(&["task", "pr", "1", "--title", "Another title", "--draft"]);

    let expected = "\
repository  yournook/app
branch      nook/1
commits     1
into        pull request #1, whose title and text stay
title       Add the file

https://github.com/yournook/app/pull/1
";
    assert_eq!(printed, expected);
    let second = fixture.checked();
    let recorded = fixture.recorded().pop().unwrap();
    assert_eq!((recorded.number, &recorded.commit), (1, &second));
    assert_eq!(fixture.github.pull_requests().len(), 1);
    // The second push goes on from the first one, so nothing was forced.
    let zero = "0".repeat(40);
    let expected = [(&zero, &first), (&first, &second)]
        .map(|(old, new)| format!("{old} {new} refs/heads/nook/1"));
    assert_eq!(fixture.github.pushes(), expected);
    let args = ["merge-base", "--is-ancestor", &first, &second];
    git(&fixture.github.repository(), &args);
}

#[test]
fn the_command_is_refused_with_the_reason_of_the_daemon() {
    let fixture = Fixture::with(
        "[pull_request]\nauto = false\n\
         [[protect]]\npaths = [\"added\"]\nreason = \"Look at it\"\n",
    );
    let _stop = fixture.started();
    fixture.wait_for_state(TaskState::NeedsReview);

    let why = fixture.refused(&["task", "pr", "1"]);
    assert!(
        why.contains("only a passed task gets a pull request"),
        "{why}"
    );

    fixture.nook(&["task", "approve", "1"]);
    fixture.commit_to_the_branch();
    let why = fixture.refused(&["task", "pr", "1"]);
    assert!(why.contains("so the task was not pushed"), "{why}");
    fixture.assert_nothing_happened();
}

#[test]
fn a_task_that_passes_gets_a_pull_request_without_a_key() {
    let fixture = Fixture::automatic();
    let _stop = fixture.started();

    let open = fixture.wait_for_pull_request();

    let commit = fixture.checked();
    assert_eq!(fixture.github.branch("nook/1"), Some(commit.clone()));
    assert_eq!((open.number, &open.commit), (1, &commit));
    let requests = fixture.github.pull_requests();
    assert_eq!(requests.len(), 1);
    let request: Value = serde_json::from_str(&requests[0]).unwrap();
    let body = "Checked by Nook:\n\n- gates: ✓ test\n- approved: nothing needed a person\n\n\
                <details>\n<summary>Prompt</summary>\n\n\
                Add the file\n\nIt is \"empty\".\n\n</details>\n";
    let expected = json!({
        "title": "Add the file",
        "head": "nook/1",
        "base": "main",
        "body": body,
        "draft": false,
    });
    assert_eq!(request, expected);
    fixture.terminal().wait_for_text(LONG, "▸PR");
}

#[test]
fn the_title_of_the_user_is_on_the_pull_request_and_on_the_commit_of_every_run() {
    let fixture = Fixture::automatic();
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let prompt = "/skill:mode Do it.\n\nYou cannot read GitHub.";
    fixture.nook(&["run", "--title", "Add the empty file", prompt]);

    let first = fixture.wait_for_pull_request();

    assert_eq!(first.title, "Add the empty file");
    let request = fixture.github.pull_requests().remove(0);
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["title"], "Add the empty file");
    let body = request["body"].as_str().unwrap();
    let asked = format!("<summary>Prompt</summary>\n\n{prompt}\n\n</details>\n");
    assert!(body.starts_with("Checked by Nook:\n"), "{body}");
    assert!(body.ends_with(&asked), "{body}");

    fixture.run_again();
    wait_until(LONG, || {
        let open = fixture.recorded().pop().expect("there is the first one");
        (open.commit != first.commit).then_some(()).ok_or("old")
    });

    let log = ["log", "--reverse", "--format=%B", "main..nook/1"];
    assert_eq!(
        git(&fixture.github.repository(), &log),
        "Add the empty file\n\nNook-Task: 1\n\n\
         Add the empty file (run 2)\n\nNook-Task: 1"
    );
}

#[test]
fn a_title_that_github_would_not_take_starts_no_task() {
    let fixture = Fixture::automatic();

    for title in [" ", "Two\nlines"] {
        let args = ["run", "a prompt", "--title", title];
        let output = fixture.command(&args).output().expect("nook should run");
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let why = String::from_utf8(output.stderr).unwrap();
        assert!(why.contains("invalid task title"), "{why}");
    }
    assert_eq!(fixture.store().tasks().unwrap(), []);
}

#[test]
fn an_approved_task_gets_a_pull_request_without_a_key() {
    let fixture = Fixture::with("[[protect]]\npaths = [\"added\"]\nreason = \"Look at it\"\n");
    let _stop = fixture.started();
    fixture.wait_for_state(TaskState::NeedsReview);
    assert!(!fixture.github.a_push_arrived());

    fixture.nook(&["task", "approve", "1", "--reason", "It is fine"]);

    let open = fixture.wait_for_pull_request();
    assert_eq!(open.commit, fixture.checked());
    assert_eq!(fixture.github.branch("nook/1"), Some(open.commit));
    let request = fixture.github.pull_requests().remove(0);
    assert!(request.contains("by a person: It is fine"), "{request}");
}

#[test]
fn a_task_with_a_note_gets_a_pull_request_once_the_user_has_read_the_note() {
    let fixture = Fixture::automatic();
    let note = "A retry can \u{1b}[2Jhang.\nIt needs an issue of its own.";
    let _ = FakeAgent::new()
        .write("added", "x\n")
        .step(Step::Stdout(format!("<nook-note>\n{note}\n</nook-note>\n")))
        .write_to(fixture.home.path());
    let _stop = fixture.started();
    fixture.wait_for_state(TaskState::NeedsReview);
    let why = fixture.refused(&["task", "pr", "1"]);
    assert!(why.contains("only a passed task"), "{why}");

    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "note: A retry can hang.");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "It needs an issue of its own.");
    terminal.send(b"a");
    terminal.wait_for_text(LONG, "This says that you have read the note of the agent.");
    assert!(!fixture.github.a_push_arrived());
    assert_eq!(fixture.github.pull_requests(), Vec::<String>::new());
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Nook pushes it to a pull request.");

    let open = fixture.wait_for_pull_request();
    assert_eq!(fixture.github.branch("nook/1"), Some(open.commit));
    // The note is for the user, and the pull request can be public.
    let request = fixture.github.pull_requests().remove(0);
    assert!(request.contains("by a person"), "{request}");
    assert!(!request.contains("hang"), "{request}");
    assert!(!request.contains("nook-note"), "{request}");
}

#[test]
fn a_retry_that_passes_goes_to_the_same_pull_request() {
    let fixture = Fixture::automatic();
    let _stop = fixture.started();
    let first = fixture.wait_for_pull_request();

    fixture.run_again();
    let second = wait_until(LONG, || {
        let open = fixture.recorded().pop().expect("there is the first one");
        (open.commit != first.commit).then_some(open).ok_or("old")
    });

    assert_eq!(second.number, first.number);
    assert_eq!(second.commit, fixture.checked());
    assert_eq!(fixture.github.pull_requests().len(), 1);
    // The second push goes on from the first one, so nothing was forced.
    let pushes = fixture.github.pushes();
    let zero = "0".repeat(40);
    let expected = [(&zero, &first.commit), (&first.commit, &second.commit)]
        .map(|(old, new)| format!("{old} {new} refs/heads/nook/1"));
    assert_eq!(pushes, expected);
    let args = ["merge-base", "--is-ancestor", &first.commit, &second.commit];
    git(&fixture.github.repository(), &args);
}

/// Git LFS uploads its files with this hook.
#[test]
fn a_pre_push_hook_of_the_repository_runs_and_can_stop_the_push() {
    let fixture = Fixture::automatic();
    let hooks = fixture.repo.path().join(".git/hooks");
    fs::create_dir_all(&hooks).unwrap();
    let script = "#!/bin/sh\necho 'no, says the hook' >&2\nexit 1\n";
    write_executable(&hooks.join("pre-push"), script);

    let _stop = fixture.started();
    let why = fixture.wait_for_failure();

    assert!(why.contains("no, says the hook"), "{why}");
    fixture.assert_nothing_happened();
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Only what passed is pushed, and never by force."
#[test]
fn a_commit_after_the_gates_is_not_pushed_and_the_card_says_why() {
    let fixture = Fixture::automatic();
    // The branch moves when Nook asks GitHub, which is after the gates and before the push.
    let gh = fixture.home.path().join("github/bin/gh");
    let real = gh.with_file_name("real-gh");
    fs::rename(&gh, &real).unwrap();
    // The script is in a file beside the program.
    fs::rename(gh.with_extension("body"), real.with_extension("body")).unwrap();
    let repo = fixture.repo.path().display();
    let script = format!(
        "#!/bin/sh\nset -eu\ncd '{repo}'\n\
         later=$(git commit-tree 'nook/1^{{tree}}' -p nook/1 -m Later)\n\
         git update-ref refs/heads/nook/1 \"$later\"\nexec '{}' \"$@\"\n",
        real.display()
    );
    write_executable(&gh, &script);

    let _stop = fixture.started();
    let why = fixture.wait_for_failure();

    assert!(why.contains("so the task was not pushed"), "{why}");
    fixture.assert_nothing_happened();
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "no PR: the branch");
    terminal.send(b"\r");
    // The reason wraps after these words in the details. A frame drawn before they
    // were laid out could show it in one line, but a busy machine may never draw it.
    terminal.wait_for_text(LONG, "so the task was not");
    // Nook finds the commit of the person in its next round, and then offers `c` in place of `p`.
    terminal.wait_for(LONG, |screen| {
        let shown = screen.contents();
        ["p tries again", "c runs the gates on the new commits"]
            .iter()
            .any(|hint| shown.contains(hint))
            .then_some(())
    });
}

#[test]
fn after_a_rejected_push_the_card_says_why_and_p_pushes_once() {
    let fixture = Fixture::automatic();
    let other = fixture.take_the_branch();
    let _stop = fixture.started();

    let why = fixture.wait_for_failure();

    assert!(why.contains("[rejected]"), "{why}");
    assert_eq!(fixture.github.branch("nook/1"), Some(other));
    fixture.assert_nothing_happened();
    let status = fixture.nook(&["status", "1"]);
    assert!(
        status.contains("no pull request  nook/1 was not pushed"),
        "{status}"
    );
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "no PR: nook/1 was not pushed");

    let remote = fixture.github.repository();
    git(&remote, &["update-ref", "-d", "refs/heads/nook/1"]);
    open(&terminal, INTO);
    confirm(&terminal, "Task 1 is in pull request #1.");

    terminal.wait_for_text(LONG, "▸PR");
    assert_eq!(fixture.store().task(id()).unwrap().push_failed, None);
    assert_eq!(fixture.github.pushes().len(), 1);
    assert_eq!(fixture.github.pull_requests().len(), 1);
}

#[test]
fn after_only_the_opening_failed_p_opens_it_and_pushes_nothing() {
    let fixture = Fixture::automatic();
    fixture.github.refuse(Some("No"));
    let _stop = fixture.started();

    let why = fixture.wait_for_failure();

    assert!(
        why.contains("nook/1 was pushed, but no pull request"),
        "{why}"
    );
    assert!(why.contains("(HTTP 422) No"), "{why}");
    assert_eq!(fixture.recorded(), []);
    assert_eq!(fixture.github.pushes().len(), 1);
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "no PR: nook/1 was pushed, but");

    fixture.github.refuse(None);
    open(&terminal, INTO);
    confirm(&terminal, "Task 1 is in pull request #1.");
    assert_eq!(fixture.github.pushes().len(), 1);
    assert_eq!(fixture.github.pull_requests().len(), 1);
}

#[test]
fn a_daemon_that_starts_after_the_push_opens_the_one_pull_request() {
    let fixture = Fixture::automatic();
    fixture.github.hold_pushes(true);
    let _stop = fixture.started();
    fixture.wait_for_push();
    fixture.kill_daemon();
    fixture.github.hold_pushes(false);
    wait_until(LONG, || {
        fixture.github.branch("nook/1").ok_or("the push goes on")
    });

    // The push is done, and nothing claims a pull request.
    assert_eq!(fixture.github.pull_requests(), Vec::<String>::new());
    assert_eq!(fixture.recorded(), []);

    fixture.nook(&["daemon", "start"]);
    assert_eq!(fixture.wait_for_pull_request().number, 1);
    assert_eq!(fixture.github.pushes().len(), 1);
    assert_eq!(fixture.github.pull_requests().len(), 1);
    assert_eq!(fixture.recorded().len(), 1);
}

#[test]
fn with_the_setting_off_nothing_is_pushed_until_p_and_later_tasks_are_once_it_is_on() {
    let fixture = Fixture::automatic();
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(&settings, "[pull_request]\nauto = false\n").unwrap();
    let _stop = fixture.passed();
    fixture.nook(&["run", "Another task", "--wait"]);
    fixture.assert_nothing_happened();

    // Only what runs from now on is pushed.
    fs::remove_file(&settings).unwrap();
    fixture.nook(&["run", "A third task", "--wait"]);
    wait_until(LONG, || {
        fixture.github.branch("nook/3").ok_or("not pushed yet")
    });
    assert_eq!(fixture.github.branch("nook/1"), None);
    assert_eq!(fixture.github.branch("nook/2"), None);
    assert_eq!(fixture.recorded(), []);

    let terminal = fixture.terminal();
    terminal.send(b"G");
    open(&terminal, INTO);
    confirm(&terminal, "is in pull request #2.");
}

#[test]
fn another_pull_request_is_not_opened_for_one_that_was_closed() {
    let fixture = Fixture::automatic();
    let _stop = fixture.started();
    fixture.wait_for_pull_request();
    // Nook has asked about it, and does not again for a minute.
    wait_until(LONG, || {
        let task = fixture.store().task(id()).unwrap();
        task.pull_request_status.map(|_| ()).ok_or("not asked yet")
    });
    fixture.github.close(1);

    fixture.run_again();
    let why = fixture.wait_for_failure();

    assert_eq!(
        why,
        "pull request #1 is not open anymore, so nothing was pushed"
    );
    assert_eq!(fixture.github.pushes().len(), 1);
    assert_eq!(fixture.github.pull_requests().len(), 1);
}
