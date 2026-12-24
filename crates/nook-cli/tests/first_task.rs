//! Runs every command of `docs/first-task.md` in a small JavaScript project, in the shell of a
//! user, with a fake Claude Code, a fake `npm`, and a GitHub that is a directory.

mod common;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs;
use std::panic::resume_unwind;
use std::thread;

use crate::judgment::says_it_started;
use common::{LONG, StopDaemon};
use nook_test_support::{
    FakeAgent, FakeGitHub, Merge, TempHome, TestRepo, stderr_of, stdout_of, wait_until,
    write_executable,
};
use serde_json::Value;

const PAGE: &str = include_str!("../../../docs/first-task.md");

const NPM: &str = r#"#!/bin/sh
case "$*" in
    ci) mkdir node_modules ;;
    'run test') test "$CI" = true && ! grep 'wrong' list.js ;;
    *) exit 64 ;;
esac
"#;

/// What the agent writes if it does its work.
const GOOD: &str = "export const message = 'The list is empty';\n";

/// Commands of the page.
type Commands = BTreeSet<&'static str>;

/// The parts of the page between lines with three backticks, each with its language and its
/// lines, and the lines outside of them.
fn parts() -> (Vec<(&'static str, Vec<&'static str>)>, Vec<&'static str>) {
    let mut fenced: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut text = Vec::new();
    let mut is_open = false;
    for line in PAGE.lines() {
        if let Some(language) = line.trim().strip_prefix("```") {
            is_open = !is_open;
            if is_open {
                fenced.push((language, Vec::new()));
            }
        } else if is_open {
            let (_, lines) = fenced.last_mut().expect("a part is open");
            lines.push(line.trim());
        } else {
            text.push(line);
        }
    }
    assert!(!is_open, "the last part has no end");
    (fenced, text)
}

/// Every line of the shell on the page, and every command of `nook` or `git` in a sentence.
fn commands_of_the_page() -> Commands {
    let (fenced, text) = parts();
    let shell = { fenced.into_iter() }
        .filter(|(language, _)| *language == "sh")
        .flat_map(|(_, lines)| lines);
    let in_text = { text.into_iter() }
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .filter(|code| code.starts_with("nook ") || code.starts_with("git "));
    shell.chain(in_text).collect()
}

/// A project of a user who has installed `nook`.
struct Project {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
    /// The commands of the page that ran here.
    ran: RefCell<Commands>,
}

impl Project {
    /// Without a remote, and with an agent that does its work.
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let bin = home.path().join("bin");
        fs::create_dir(&bin).expect("the directory should be created");
        let starts = |program: &str| format!("#!/bin/sh\nexec '{program}' \"$@\"\n");
        let agent = home.path().join("agent.sh");
        for (name, script) in [
            ("nook", &*starts(env!("CARGO_BIN_EXE_nook"))),
            ("claude", &starts(&agent.to_string_lossy())),
            ("npm", NPM),
            // The sandbox of the agent needs them on Linux.
            ("bwrap", "#!/bin/sh\n"),
            ("socat", "#!/bin/sh\n"),
        ] {
            write_executable(&bin.join(name), script);
        }
        let profile = home.path().join(".profile");
        let of_github = fs::read_to_string(&profile).expect("the profile should be read");
        let text = format!("{of_github}PATH='{}':$PATH\n", bin.display());
        fs::write(profile, text).expect("the profile should be written");

        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write("package.json", r#"{"scripts": {"test": "vitest"}}"#)
            .write("package-lock.json", "{}")
            .write(".gitignore", "node_modules\n")
            .write("list.js", "export const message = '';\n")
            .commit("start");
        let project = Self {
            home,
            repo,
            github,
            ran: RefCell::default(),
        };
        project.set_agent(|agent| agent.write("list.js", GOOD));
        project
    }

    /// Adds the remote on GitHub, which `main` follows as after `git clone`.
    fn add_remote(&self) {
        self.github.be_origin_of(&self.repo);
        for (name, value) in [("remote", "origin"), ("merge", "refs/heads/main")] {
            let name = format!("branch.main.{name}");
            self.repo.git(&["config", &name, value]);
        }
    }

    /// Says what the agent does from its next run on.
    fn set_agent(&self, does: impl FnOnce(FakeAgent) -> FakeAgent) {
        let agent = does(FakeAgent::new().step(says_it_started()));
        let _ = agent.write_to(self.home.path());
    }

    /// Runs `command` in a login shell and returns what it printed.
    #[track_caller]
    fn shell(&self, command: &str) -> String {
        let mut shell = self.home.command("/bin/sh");
        shell
            .args(["-lc", command])
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        let output = shell.output().expect("the shell should run");
        let (stdout, stderr) = (stdout_of(&output), stderr_of(&output));
        assert!(output.status.success(), "{command}: {stdout}{stderr}");
        stdout
    }

    /// Runs a command that is on the page, and remembers that.
    #[track_caller]
    fn run(&self, command: &'static str) -> String {
        self.ran.borrow_mut().insert(command);
        self.shell(command)
    }

    /// Follows the page until the `nook.toml` is committed.
    fn set_up(&self) {
        self.run("nook init");
        let tried = self.run("nook init --try");
        assert!(tried.contains("the gate \"test\" passed"), "{tried}");
        self.run("git add :/nook.toml && git commit -m \"Add nook.toml\" -- :/nook.toml");
    }

    /// Starts task 1 as the page does, and waits until it is in `state`.
    #[track_caller]
    fn run_task(&self, state: &str) {
        let started = self.run("nook run \"Show a message when the list is empty\"");
        assert!(started.contains("task 1"), "{started}");
        self.wait_for(state, None);
    }

    /// Waits until task 1 is in `state`, and until its details have `field` if one is given.
    #[track_caller]
    fn wait_for(&self, state: &str, field: Option<&str>) {
        wait_until(LONG, || {
            let json = self.shell("nook status 1 --json");
            let json: Value = serde_json::from_str(&json).expect("the output is JSON");
            let task = &json["task"];
            let has_field = field.is_none_or(|field| !task[field].is_null());
            let is_there = task["state"] == state && has_field;
            is_there.then_some(()).ok_or_else(|| task.to_string())
        });
    }

    #[track_caller]
    fn assert_main_has_the_change(&self) {
        let file = self.repo.git(&["show", "main:list.js"]);
        assert_eq!(file, GOOD.trim_end());
    }
}

fn a_task_that_passes_gets_a_pull_request() -> Commands {
    let project = Project::new();
    project.add_remote();
    let _stop = StopDaemon(&project.home);
    project.set_up();
    project.run("git push");
    let pushed = project.github.branch("main");
    assert_eq!(pushed, Some(project.repo.head()));
    project.run_task("passed");
    project.wait_for("passed", Some("pull_request"));

    let status = project.run("nook status 1");
    let address = "https://github.com/yournook/app/pull/1";
    assert!(status.contains(address), "{status}");
    let diff = project.run("nook task diff 1");
    assert!(diff.contains(&format!("+{GOOD}")), "{diff}");

    project.github.merge(1, Merge::Commit);
    project.run("git pull");
    project.assert_main_has_the_change();
    project.ran.take()
}

fn without_github_a_task_ends_with_a_branch_and_the_status_says_why() -> Commands {
    let project = Project::new();
    let _stop = StopDaemon(&project.home);
    project.set_up();
    project.run_task("passed");
    project.wait_for("passed", Some("push_failed"));

    let status = project.run("nook status 1");
    let line = { status.lines() }.find(|line| line.trim().starts_with("no pull request"));
    let line = line.unwrap_or_else(|| panic!("it does not say why: {status}"));
    let (fenced, _) = parts();
    let shown: Vec<_> = { fenced.into_iter() }
        .filter(|(language, _)| *language == "text")
        .flat_map(|(_, lines)| lines)
        .collect();
    assert_eq!(shown, [line.trim()]);

    project.run("git merge nook/1");
    project.assert_main_has_the_change();
    project.run("nook task clean 1");
    project.wait_for("cleaned", None);
    assert_eq!(project.repo.git(&["branch", "--list", "nook/1"]), "");
    project.ran.take()
}

fn a_pull_request_can_be_opened_once_there_is_a_remote() -> Commands {
    let project = Project::new();
    let _stop = StopDaemon(&project.home);
    project.set_up();
    project.run_task("passed");
    project.wait_for("passed", Some("push_failed"));

    project.add_remote();
    project.run("nook task pr 1");
    assert_eq!(project.github.pull_requests().len(), 1);
    project.ran.take()
}

/// A task that changed the `package.json`, which a person then judges with `command`.
fn needs_review_until(command: &'static str, state: &str) -> Commands {
    let project = Project::new();
    let _stop = StopDaemon(&project.home);
    let package = r#"{"scripts": {"test": "vitest run"}}"#;
    project.set_agent(|agent| agent.write("package.json", package));
    project.set_up();
    project.run_task("needs_review");

    let status = project.run("nook status 1");
    let (_, signals) = status.split_once("\nsignals\n").expect("it has signals");
    assert!(signals.contains("package.json"), "{status}");
    project.run(command);
    project.wait_for(state, None);
    project.ran.take()
}

fn a_change_that_needs_review_can_be_approved() -> Commands {
    needs_review_until("nook task approve 1", "passed")
}

fn a_change_that_needs_review_can_be_rejected() -> Commands {
    needs_review_until("nook task reject 1 --reason \"Keep the scripts\"", "failed")
}

fn the_agent_fixes_a_task_that_failed() -> Commands {
    let project = Project::new();
    let _stop = StopDaemon(&project.home);
    project.set_agent(|agent| agent.write("list.js", "the wrong text\n"));
    project.set_up();
    project.run_task("failed");

    let log = project.run("nook task log 1 test");
    assert!(log.contains("the wrong text"), "{log}");
    project.set_agent(|agent| agent.write("list.js", GOOD));
    project.run("nook task fix 1");
    project.wait_for("passed", None);
    project.ran.take()
}

fn a_task_with_an_error_runs_again() -> Commands {
    let project = Project::new();
    let _stop = StopDaemon(&project.home);
    project.set_agent(|agent| agent.exit(7));
    project.set_up();
    project.run_task("error");

    let status = project.run("nook status 1");
    assert!(status.contains("the agent exited with code 7"), "{status}");
    project.set_agent(|agent| agent.write("list.js", GOOD));
    project.run("nook task retry 1");
    project.wait_for("passed", None);
    project.ran.take()
}

#[test]
fn every_command_of_the_page_does_what_the_page_says() {
    let walks: [fn() -> Commands; 7] = [
        a_task_that_passes_gets_a_pull_request,
        without_github_a_task_ends_with_a_branch_and_the_status_says_why,
        a_pull_request_can_be_opened_once_there_is_a_remote,
        a_change_that_needs_review_can_be_approved,
        a_change_that_needs_review_can_be_rejected,
        the_agent_fixes_a_task_that_failed,
        a_task_with_an_error_runs_again,
    ];
    let ran: Commands = thread::scope(|scope| {
        let running = walks.map(|walk| scope.spawn(walk));
        { running.into_iter() }
            .flat_map(|walk| walk.join().unwrap_or_else(|panic| resume_unwind(panic)))
            .collect()
    });
    assert_eq!(ran, commands_of_the_page());
}
