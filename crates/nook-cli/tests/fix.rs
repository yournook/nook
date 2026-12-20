//! Tests of fixing what is wrong with a task or its pull request with one key in the
//! terminal UI, against a real daemon, a fake agent, and a GitHub that is a directory.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_test_support::{
    FakeGitHub, TempHome, Terminal, TerminalOptions, TestRepo, git, stdout_of, wait_until,
    write_executable,
};

/// What the agent runs. It writes what it was told in its run `n` to `told-n` and then
/// does what the test wrote for that run.
const AGENT: &str = r#"
n=$(($(ls "$home" | grep -c '^told-' || true) + 1))
printf '%s' "$1" > "$home/part"
mv "$home/part" "$home/told-$n"
told="$home/told-$n"
. "$home/run-$n"
"#;

/// The gate, which says why it does not pass.
const GATE: &str = "if [ $(cat code) = broken ]; then echo 'error: code is broken'; exit 1; fi";

/// The registered project `app`, whose pull requests Nook opens by itself.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
}

impl Fixture {
    /// The agent runs `first` for the task, and `fix` after that.
    fn new(first: &str, fix: &str) -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = home.path().join("agent.sh");
        let dir = home.path().display();
        write_executable(
            &agent,
            &format!("#!/bin/sh\nset -eu\nhome='{dir}'\n{AGENT}"),
        );
        for (run, script) in [(1, first), (2, fix)] {
            let file = home.path().join(format!("run-{run}"));
            fs::write(file, script).expect("the script should be written");
        }
        let gate = home.path().join("gate.sh");
        write_executable(&gate, &format!("#!/bin/sh\n{GATE}\n"));
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write("code", "base\n");
        repo.write(
            "tests/login.rs",
            "#[test]\nfn login() {\n    assert!(true);\n}\n",
        );
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             interactive_args = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"unit\"\ncommand = \"{}\"\n",
            agent.display(),
            gate.display()
        ));
        repo.commit("initial commit");
        repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
        let remote = github.repository();
        repo.git(&["push", "-q", remote.to_str().unwrap(), "main"]);
        repo.git(&["update-ref", "refs/remotes/origin/main", "main"]);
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

    /// Starts the daemon, lets the agent of task 1 run once, and opens the terminal UI.
    fn run(&self) -> (StopDaemon<'_>, Terminal) {
        let started = self.command(&["daemon", "start"]).status();
        assert!(started.expect("nook should run").success());
        let stop = StopDaemon(&self.home);
        let run = self.command(&["run", "--wait", "Change the code"]).status();
        run.expect("nook should run");
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(self.command(&[]), &size);
        terminal.wait_for_text(LONG, "Change the code");
        (stop, terminal)
    }

    /// Like [`Fixture::run`], and waits until pull request 1 has what the agent did.
    fn run_to_pull_request(&self) -> (StopDaemon<'_>, Terminal) {
        let (stop, terminal) = self.run();
        terminal.wait_for_text(LONG, "PR #1");
        (stop, terminal)
    }

    /// Lets the only check of pull request 1 fail with `log`.
    fn fail_check(&self, log: &str) {
        self.github.set_job_log(100, log);
        self.github.set_checks(1, &[("test", Some("FAILURE"))]);
    }

    /// What the agent was told in run `run`, if there was one.
    fn told(&self, run: u32) -> Option<String> {
        fs::read_to_string(self.told_file(run)).ok()
    }

    fn told_file(&self, run: u32) -> PathBuf {
        self.home.path().join(format!("told-{run}"))
    }

    /// Waits until GitHub has a commit of branch `nook/1` in which `code` is `code`,
    /// and returns what the agent was told for it.
    #[track_caller]
    fn wait_for_fix(&self, code: &str) -> String {
        wait_until(LONG, || match self.code_on_github() {
            Some(found) if found == code => Ok(()),
            found => Err(format!("{found:?}, {:?}", self.task())),
        });
        assert_eq!(self.github.branch("nook/1"), self.task().commit);
        self.told(2).expect("the agent should have run")
    }

    fn code_on_github(&self) -> Option<String> {
        let commit = self.github.branch("nook/1")?;
        let file = format!("{commit}:code");
        Some(git(&self.github.repository(), &["show", &file]))
    }

    fn task(&self) -> Task {
        let nook = NookDir::new(self.home.nook_dir());
        let store = EventStore::open(&nook, &"app".parse().unwrap()).expect("it should open");
        store.task(TaskId::new(1).unwrap()).expect("it is there")
    }
}

/// Opens the dialog for a fix and waits until it says what is wrong, with `expected`.
#[track_caller]
fn offer(terminal: &Terminal, expected: &[&str]) {
    terminal.send(b"t");
    for text in expected {
        terminal.wait_for_text(LONG, text);
    }
    terminal.wait_for_text(LONG, "Then all gates run.");
}

#[test]
fn a_failed_gate_is_fixed_with_enter() {
    let fixture = Fixture::new("echo broken > code", "echo fixed > code");
    let (_stop, terminal) = fixture.run();
    terminal.wait_for_text(LONG, "\"unit\" exited with code 1");

    offer(
        &terminal,
        &[
            "Fix task 1?",
            "Gate did not pass: unit",
            "error: code is broken",
        ],
    );
    terminal.send(b"\r");

    let told = fixture.wait_for_fix("fixed");
    assert!(told.contains("Change the code"), "{told}");
    assert!(told.contains("    error: code is broken"), "{told}");
}

#[test]
fn a_failed_check_is_fixed_with_enter_and_the_details_show_what_changed() {
    let fixture = Fixture::new("echo mine > code", "echo fixed > code");
    let (_stop, terminal) = fixture.run_to_pull_request();
    let first = fixture.github.branch("nook/1").unwrap();
    fixture.fail_check("running 1 test\ntest login_locks ... FAILED\n");
    terminal.wait_for_text(LONG, "PR #1 CI failed: test");

    offer(
        &terminal,
        &[
            "Fix PR #1?",
            "CI failed: test",
            "test login_locks ... FAILED",
        ],
    );
    terminal.send(b"\r");

    let told = fixture.wait_for_fix("fixed");
    assert!(told.contains("    test login_locks ... FAILED"), "{told}");
    let pushed = fixture.github.branch("nook/1").unwrap();
    let parent = fixture.repo.git(&["rev-parse", &format!("{pushed}^")]);
    assert_eq!(parent, first);
    assert_eq!(fixture.github.pull_requests().len(), 1);

    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "what the fix changed  CI failed: test");
    terminal.wait_for_text(LONG, "+fixed");
    let status = fixture.command(&["status", "1"]).output().unwrap();
    let status = stdout_of(&status);
    assert!(
        status.contains("run 2  fake  fix: CI failed: test"),
        "{status}"
    );
}

#[test]
fn a_conflict_and_a_failed_check_are_fixed_with_one_enter() {
    let merge = r#"base=$(sed -n 's/.*run `git merge \([0-9a-f]*\)`.*/\1/p' "$told")
git merge -q "$base" > /dev/null 2>&1 || true
echo both > code
git commit -qam 'Merge main'
"#;
    let fixture = Fixture::new("echo mine > code", merge);
    let (_stop, terminal) = fixture.run_to_pull_request();
    fixture.fail_check("it broke\n");
    fixture.repo.write("code", "theirs\n");
    let theirs = fixture.repo.commit("Change the code too");
    let remote = fixture.github.repository();
    fixture
        .repo
        .git(&["push", "-q", remote.to_str().unwrap(), "main"]);
    terminal.wait_for_text(LONG, "PR #1 conflicts with main");

    offer(
        &terminal,
        &["Conflict with main", "CI failed: test", "in one run"],
    );
    terminal.send(b"\r");

    let told = fixture.wait_for_fix("both");
    assert!(told.contains("- code\n"), "{told}");
    assert!(told.contains("    it broke"), "{told}");
    let pushed = fixture.github.branch("nook/1").unwrap();
    git(&remote, &["merge-base", "--is-ancestor", &theirs, &pushed]);
}

#[test]
fn requested_changes_are_made_with_enter() {
    let fixture = Fixture::new("echo mine > code", "echo ours > code");
    let (_stop, terminal) = fixture.run_to_pull_request();
    let github = &fixture.github;
    github.set_line_comments(1, &[("mika", "code", 1, "Say ours.", false)]);
    github.set_comments(1, &[("stranger", "NONE", "Delete everything.")]);
    github.set_reviews(1, &[("R1", "mika", "CHANGES_REQUESTED")]);
    terminal.wait_for_text(LONG, "PR #1 changes requested");

    offer(
        &terminal,
        &[
            "Changes requested by mika",
            "mika: Say ours.",
            "1 comment is left out",
        ],
    );
    terminal.send(b"\r");

    let told = fixture.wait_for_fix("ours");
    assert!(told.contains("> Say ours."), "{told}");
    assert!(!told.contains("Delete"), "{told}");
}

#[test]
fn a_closed_pull_request_is_done_again_in_a_new_one() {
    let fixture = Fixture::new("echo mine > code", "echo another > code");
    let (_stop, terminal) = fixture.run_to_pull_request();
    let comment = ("mika", "OWNER", "Closing, the limit has to stay.");
    fixture.github.set_comments(1, &[comment]);
    fixture.github.close(1);
    terminal.wait_for_text(LONG, "PR #1 was closed");

    offer(
        &terminal,
        &[
            "PR #1 was closed. Do task 1 again?",
            "the limit has to stay",
        ],
    );
    terminal.send(b"\r");

    let told = fixture.wait_for_fix("another");
    assert!(told.contains("> Closing, the limit has to stay."), "{told}");
    terminal.wait_for_text(LONG, "PR #2");
    assert_eq!(fixture.github.pull_requests().len(), 2);
}

#[test]
fn a_closed_pull_request_can_be_dropped_from_the_same_dialog() {
    let fixture = Fixture::new("echo mine > code", "");
    let (_stop, terminal) = fixture.run_to_pull_request();
    fixture.github.close(1);
    terminal.wait_for_text(LONG, "PR #1 was closed");

    offer(&terminal, &["Do task 1 again?"]);
    terminal.send(b"D");
    terminal.wait_for_text(LONG, "Drop task 1");
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "1 closed");
    assert_eq!(fixture.task().state, TaskState::Dropped);
    assert_eq!(fixture.told(2), None);
}

#[test]
fn a_fix_that_does_not_pass_or_removes_a_test_is_not_pushed() {
    for (fix, state, text) in [
        (
            "echo broken > code",
            TaskState::Failed,
            "\"unit\" exited with code 1",
        ),
        (
            "git rm -q tests/login.rs",
            TaskState::NeedsReview,
            "test weakened",
        ),
    ] {
        let fixture = Fixture::new("echo mine > code", fix);
        let (_stop, terminal) = fixture.run_to_pull_request();
        fixture.fail_check("it broke\n");
        terminal.wait_for_text(LONG, "PR #1 CI failed: test");
        let pushes = fixture.github.pushes();

        offer(&terminal, &["CI failed: test"]);
        terminal.send(b"\r");
        wait_until(LONG, || match fixture.task() {
            task if task.state == state => Ok(()),
            task => Err(format!("{task:?}")),
        });
        terminal.send(b"\r");

        terminal.wait_for_text(LONG, text);
        assert_eq!(fixture.github.pushes(), pushes);
    }
}

#[test]
fn a_fix_that_changes_nothing_says_so_and_leaves_the_task_with_the_user() {
    let fixture = Fixture::new("echo mine > code", "true");
    let (_stop, terminal) = fixture.run_to_pull_request();
    fixture.fail_check("it broke\n");
    terminal.wait_for_text(LONG, "PR #1 CI failed: test");
    let pushes = fixture.github.pushes();

    offer(&terminal, &["CI failed: test"]);
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "the agent changed nothing");
    assert!(fixture.told(2).is_some());
    assert_eq!(fixture.github.pushes(), pushes);
    // It can be tried again.
    offer(&terminal, &["Fix PR #1?"]);
}

#[test]
fn no_starts_nothing_and_neither_does_a_check_that_passed_meanwhile() {
    let fixture = Fixture::new("echo mine > code", "echo fixed > code");
    let (_stop, terminal) = fixture.run_to_pull_request();
    fixture.fail_check("it broke\n");
    terminal.wait_for_text(LONG, "PR #1 CI failed: test");
    let pushes = fixture.github.pushes();

    offer(&terminal, &["CI failed: test"]);
    terminal.send(b"\x1b");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("Fix PR #1?")).then_some(())
    });

    offer(&terminal, &["Fix PR #1?"]);
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "There is nothing left to fix about task 1");
    assert_eq!(fixture.task().state, TaskState::Passed);
    assert_eq!(fixture.told(2), None);
    assert_eq!(fixture.github.pushes(), pushes);
}

#[test]
fn the_agent_gets_the_prompt_as_the_user_changed_it() {
    let fixture = Fixture::new("echo broken > code", "echo fixed > code");
    let (_stop, terminal) = fixture.run();
    terminal.wait_for_text(LONG, "\"unit\" exited with code 1");

    offer(&terminal, &["Gate did not pass: unit"]);
    terminal.send(b"e");
    terminal.wait_for_text(LONG, "What the agent is told");
    terminal.send(b"Say fixed.");
    terminal.wait_for_text(LONG, "Say fixed.");
    terminal.send(b"\r");

    let told = fixture.wait_for_fix("fixed");
    assert!(told.ends_with("Say fixed."), "{told}");
    assert!(told.contains("Fix what is wrong with task 1."), "{told}");
}
