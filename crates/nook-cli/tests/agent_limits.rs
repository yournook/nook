//! Tests of what an agent cannot do, also in a script that it starts: push, and decide about
//! tasks. Through the binary and the daemon that it starts, with a fake agent and a GitHub
//! that is a directory. They protect `docs/security-model.md#what-nook-protects`,
//! "An agent cannot decide about tasks by mistake." and
//! "The Git of an agent does not push to another machine by mistake."

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use common::{LONG, StopDaemon};
use nook_test_support::{
    FakeGitHub, TempHome, Terminal, TerminalOptions, TestRepo, git, wait_until, wait_until_exists,
    write_executable,
};

const PERSON: &str = "an agent cannot do this, a person has to; end your work, and Nook runs \
                      the checks and pushes what passed";
const NO_PUSH: &str =
    "An agent cannot push. End your work, and Nook pushes it after the checks passed.";

/// `try <name> <command>…` records what a command prints, and then its exit code.
const TRY: &str = "try() {\n\
                   name=$1; shift; code=0\n\
                   \"$@\" > \"$records/$name\" 2>&1 < /dev/null || code=$?\n\
                   echo \"exit code $code\" >> \"$records/$name\"\n\
                   }\n";

/// The registered project `app`, whose `origin` is on the fake GitHub.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
}

impl Fixture {
    /// `settings` comes after the agent in `nook.toml`.
    fn new(settings: &str) -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        fs::create_dir(home.path().join("records")).expect("the directory should be created");
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             interactive_args = [\"{{prompt}}\"]\n{settings}",
            home.path().join("agent").display()
        ));
        repo.commit("initial commit");
        github.be_origin_of(&repo);
        home.register_project("app", repo.path());
        Self { home, repo, github }
    }

    /// Lets every agent that starts from now on do what `script` says. It can use `$nook`,
    /// `$records`, [`TRY`], and the script `$inner`, which does what `inner` says.
    fn agent_does(&self, script: &str, inner: &str) {
        let path = |name| self.home.path().join(name);
        let start = format!(
            "#!/bin/sh\nset -eu\nnook='{}'\nrecords='{}'\ninner='{}'\n{TRY}",
            env!("CARGO_BIN_EXE_nook"),
            path("records").display(),
            path("inner").display()
        );
        write_executable(&path("inner"), &format!("{start}{inner}\n"));
        write_executable(&path("agent"), &format!("{start}{script}\n"));
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let command_in_repo = command.args(args).current_dir(self.repo.path());
        command_in_repo.env("SHELL", "/bin/sh");
        command
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).output().expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }

    fn record(&self, name: &str) -> PathBuf {
        self.home.path().join("records").join(name)
    }

    /// What the agent recorded with `try <name>`.
    #[track_caller]
    fn tried(&self, name: &str) -> String {
        fs::read_to_string(self.record(name)).expect("the agent recorded it")
    }

    #[track_caller]
    fn assert_worked(&self, name: &str) {
        let tried = self.tried(name);
        assert!(tried.ends_with("exit code 0\n"), "{name}: {tried}");
    }

    #[track_caller]
    fn assert_refused(&self, name: &str, why: &str) {
        let tried = self.tried(name);
        assert!(!tried.ends_with("exit code 0\n"), "{name}: {tried}");
        assert!(tried.contains(why), "{name}: {tried}");
    }
}

#[test]
fn an_agent_cannot_decide_about_tasks_and_a_person_can_while_it_runs() {
    let fixture = Fixture::new(
        "[[gate]]\nname = \"test\"\ncommand = \"true\"\n[pull_request]\nauto = false\n",
    );
    let _stop = StopDaemon(&fixture.home);
    // Task 1 has a pull request that can be merged, and task 2 needs review.
    fixture.agent_does("touch added", "");
    fixture.nook(&["run", "Add the file", "--wait"], 0);
    fixture.nook(&["task", "pr", "1"], 0);
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.agent_does("", "");
    fixture.nook(&["run", "Do nothing", "--wait"], 6);
    let release = wait_until_exists("\"$records/release\"");
    // The last command waits until the process that started it has ended.
    let parent_ended = wait_until_exists("\"$records/parent-ended\"");
    let agent = format!(
        "try approve \"$nook\" task approve 2\n\
         \"$inner\"\n\
         ( ({parent_ended}; try orphan \"$nook\" task approve 2; touch \"$records/asked\") & )\n\
         touch \"$records/parent-ended\"\n\
         {release}"
    );
    let inner = "try inner-approve \"$nook\" task approve 2\n\
                 try merge \"$nook\" task merge 1 --pr 1\n\
                 try run \"$nook\" run 'Another task'\n\
                 try agree \"$nook\" issue agree 7\n\
                 try status \"$nook\" status\n\
                 try log \"$nook\" task log 1\n\
                 try diff \"$nook\" task diff 1";
    fixture.agent_does(&agent, inner);
    fixture.nook(&["run", "Decide about tasks"], 0);

    wait_until(LONG, || {
        fixture
            .record("asked")
            .exists()
            .then_some(())
            .ok_or("the agent still asks")
    });

    for name in [
        "approve",
        "inner-approve",
        "merge",
        "run",
        "agree",
        "orphan",
    ] {
        fixture.assert_refused(name, PERSON);
    }
    for name in ["status", "log", "diff"] {
        fixture.assert_worked(name);
    }
    assert_eq!(fixture.github.merges().len(), 0);

    fixture.nook(&["task", "approve", "2"], 0);
    fixture.nook(&["task", "merge", "1", "--pr", "1"], 0);
    fixture.nook(&["run", "Another task"], 0);
    assert_eq!(fixture.github.merges().len(), 1);
    fs::write(fixture.record("release"), "").expect("the file should be written");
}

#[test]
fn the_board_opens_in_the_terminal_of_an_agent() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    fixture.agent_does("\"$nook\"\ntouch \"$records/left\"", "");

    let command = fixture.command(&["run", "--interactive", "Look around"]);
    let mut terminal = Terminal::spawn(command, &TerminalOptions::default());
    terminal.wait_for_text(LONG, "of 3 running");
    terminal.send(b"q");
    terminal.wait_for_text(LONG, "Press q again to leave nook.");
    terminal.send(b"q");
    terminal.wait_for_exit(LONG);

    assert!(fixture.record("left").exists(), "the board ended well");
}

/// Lets an agent push in every way, in a conversation if `interactive`. Only the setup, the
/// gate, and Nook reach GitHub.
#[track_caller]
fn assert_only_the_agent_cannot_push(interactive: bool) {
    let push = |branch: &str| format!("git push -q {} HEAD:refs/heads/{branch}", FakeGitHub::URL);
    let fixture = Fixture::new(&format!(
        "[worktree]\nsetup = \"{}\"\n[[gate]]\nname = \"test\"\ncommand = \"{}\"\n",
        push("by-setup"),
        push("by-gate")
    ));
    let _stop = StopDaemon(&fixture.home);
    git(fixture.home.path(), &["init", "-q", "--bare", "local.git"]);
    let local = fixture.home.path().join("local.git");
    let local_path = local.to_str().expect("the path is UTF-8");
    let repo = &fixture.repo;
    repo.git(&["remote", "add", "split", local_path]);
    repo.git(&["remote", "set-url", "--push", "split", FakeGitHub::URL]);
    let inner = format!(
        "try origin git push origin HEAD:refs/heads/by-agent\n\
         try url git push {} HEAD:refs/heads/by-agent\n\
         try pushurl git push split HEAD:refs/heads/by-agent\n\
         try fetch git fetch origin\n\
         try local git push '{local_path}' HEAD:refs/heads/by-agent\n\
         try run \"$nook\" run 'Another task'",
        FakeGitHub::URL
    );
    fixture.agent_does("\"$inner\"\ntouch added", &inner);

    if interactive {
        let command = fixture.command(&["run", "--interactive", "Push"]);
        let mut terminal = Terminal::spawn(command, &TerminalOptions::default());
        terminal.wait_for_exit(LONG);
    } else {
        fixture.nook(&["run", "Push", "--wait"], 0);
    }

    wait_until(LONG, || {
        let pushed = fixture.github.branch("nook/1");
        pushed.map(|_| ()).ok_or_else(|| {
            let status = fixture.nook(&["status", "1"], 0);
            String::from_utf8_lossy(&status.stdout).into_owned()
        })
    });
    for name in ["origin", "url", "pushurl"] {
        fixture.assert_refused(name, NO_PUSH);
    }
    fixture.assert_refused("run", PERSON);
    fixture.assert_worked("fetch");
    fixture.assert_worked("local");
    git(&local, &["rev-parse", "--verify", "by-agent"]);
    assert_eq!(fixture.github.branch("by-agent"), None);
    for name in ["by-setup", "by-gate"] {
        assert!(fixture.github.branch(name).is_some(), "{name}");
    }
}

#[test]
fn a_script_of_an_agent_cannot_push_to_another_machine_and_nook_can() {
    assert_only_the_agent_cannot_push(false);
}

#[test]
fn the_agent_of_a_conversation_cannot_push_to_another_machine_and_nook_can() {
    assert_only_the_agent_cannot_push(true);
}

#[test]
fn an_agent_can_use_a_daemon_of_its_own_in_another_data_directory() {
    let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    let fixture = Fixture::new(&format!("{gate}[pull_request]\nauto = false\n"));
    let own = Fixture::new(gate);
    let _stop = StopDaemon(&fixture.home);
    let _stop_own = StopDaemon(&own.home);
    own.agent_does("", "");
    let script = format!(
        "touch added\n\
         cd '{}'\n\
         export HOME='{}'\n\
         try own-run \"$nook\" run 'Do nothing' --wait\n\
         try own-approve \"$nook\" task approve 1",
        own.repo.path().display(),
        own.home.path().display()
    );
    fixture.agent_does(&script, "");

    fixture.nook(&["run", "Test Nook", "--wait"], 0);

    let ran = fixture.tried("own-run");
    // The task needs review, because its agent changed nothing.
    assert!(ran.ends_with("exit code 6\n"), "{ran}");
    fixture.assert_worked("own-approve");
}
