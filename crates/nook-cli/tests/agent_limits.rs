//! What an agent cannot do, also in a script that it starts: push, and decide about tasks. GitHub
//! is a directory here. These protect `docs/security-model.md#what-nook-protects`, "An agent cannot
//! decide about tasks by mistake." and "The Git of an agent does not push to another machine by
//! mistake."

mod common;

use std::fs;
use std::path::PathBuf;

use common::LONG;
use common::project::{FAKE, GitHubProject};
use nook_test_support::{
    FakeGitHub, TempHome, Terminal, TerminalOptions, git, wait_until, wait_until_exists,
    write_executable,
};

const PERSON: &str = "an agent cannot do this, a person has to, and the same goes for a gate, a \
                      setup, and a teardown; end your work, and nook runs the checks and pushes \
                      what passed";
const NO_PUSH: &str =
    "An agent cannot push. End your work, and nook pushes it after the checks passed.";

/// `try <name> <command>…` records what a command prints, and then its exit code.
const TRY: &str = "try() {\n\
                   name=$1; shift; code=0\n\
                   \"$@\" > \"$records/$name\" 2>&1 < /dev/null || code=$?\n\
                   echo \"exit code $code\" >> \"$records/$name\"\n\
                   }\n";

impl GitHubProject {
    /// `settings` comes after the agent in `nook.toml`.
    fn new(settings: &str) -> Self {
        let home = TempHome::new();
        fs::create_dir(home.path().join("records")).expect("the directory should be created");
        let settings = format!("{FAKE}interactive_args = [\"{{prompt}}\"]\n{settings}");
        Self::create(home, &[], &settings)
    }

    /// It counts for every agent that starts from now on. It can use `$nook`, `$records`, [`TRY`],
    /// and the script `$inner`, which does what `inner` says.
    fn agent_does(&self, script: &str, inner: &str) {
        let path = |name| self.path(name);
        let start = format!(
            "#!/bin/sh\nset -eu\nnook='{}'\nrecords='{}'\ninner='{}'\n{TRY}",
            env!("CARGO_BIN_EXE_nook"),
            path("records").display(),
            path("inner").display()
        );
        write_executable(&path("inner"), &format!("{start}{inner}\n"));
        write_executable(&path("agent.sh"), &format!("{start}{script}\n"));
    }

    fn record(&self, name: &str) -> PathBuf {
        self.path("records").join(name)
    }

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
    let fixture = GitHubProject::new(
        "[[gate]]\nname = \"test\"\ncommand = \"true\"\n[pull_request]\nauto = false\n",
    );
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

/// They can run what an agent wrote, such as a test.
#[test]
fn what_a_step_of_a_task_starts_is_no_person() {
    let fixture = GitHubProject::new(
        "[worktree]\nsetup = \"{home}/inner setup\"\nteardown = \"{home}/inner teardown\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"{home}/inner gate\"\n\
         [[gate]]\nname = \"never\"\ncommand = \"false\"\n",
    );
    let inner = "step=$1\n\
                 try \"$step\" \"$nook\" run 'Another task'\n\
                 try \"$step-status\" \"$nook\" status";
    fixture.agent_does("touch added", inner);
    // A task that passed would be pushed, and nobody can drop it meanwhile.
    fixture.nook(&["run", "Add the file", "--wait"], 4);
    fixture.nook(&["task", "drop", "1"], 0);
    for step in ["setup", "gate", "teardown"] {
        fixture.assert_refused(step, PERSON);
        fixture.assert_worked(&format!("{step}-status"));
    }
}

#[test]
fn the_board_opens_in_the_terminal_of_an_agent() {
    let fixture = GitHubProject::new("");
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

/// In a conversation if `interactive`. Only the setup, the gate, and Nook reach GitHub.
#[track_caller]
fn assert_only_the_agent_cannot_push(interactive: bool) {
    let push = |branch: &str| format!("git push -q {} HEAD:refs/heads/{branch}", FakeGitHub::URL);
    let fixture = GitHubProject::new(&format!(
        "[worktree]\nsetup = \"{}\"\n[[gate]]\nname = \"test\"\ncommand = \"{}\"\n",
        push("by-setup"),
        push("by-gate")
    ));
    git(fixture.home.path(), &["init", "-q", "--bare", "local.git"]);
    let local = fixture.path("local.git");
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
        pushed
            .map(|_| ())
            .ok_or_else(|| fixture.prints(&["status", "1"]))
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
    let fixture = GitHubProject::new(&format!("{gate}[pull_request]\nauto = false\n"));
    let own = GitHubProject::new(gate);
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

    fixture.nook(&["run", "Test nook", "--wait"], 0);

    let ran = fixture.tried("own-run");
    // The task needs review, because its agent changed nothing.
    assert!(ran.ends_with("exit code 6\n"), "{ran}");
    fixture.assert_worked("own-approve");
}
