//! Tests of `nook task log` and `nook task diff`, through the binary and the
//! daemon.

mod common;

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};

use common::{LONG, StopDaemon};
use nook_core::records::queue::Priority;
use nook_core::records::store::EventStore;
use nook_core::records::task::{TaskId, TaskState};
use nook_core::records::task_log::SETTLED;
use nook_core::records::transition::Trigger;
use nook_core::system::paths::NookDir;
use nook_protocol::event::{StateChanged, TaskCreated};
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, stderr_of, stdout_of, wait_until, wait_until_exists,
};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

/// The registered project `app`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// A project with these checks, as names and commands. `{home}` in a command
    /// stands for the home directory.
    fn new(agent: &FakeAgent, checks: &[(&str, &str)]) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let mut config = format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n",
            agent.path().display()
        );
        let home_path = home.path().to_str().expect("the path is UTF-8");
        for (name, command) in checks {
            let command = command.replace("{home}", home_path);
            let _ = write!(
                config,
                "[[gate]]\nname = {name:?}\ncommand = '''{command}'''\n"
            );
        }
        repo.write_nook_toml(&config);
        repo.write("changed", "one\ntwo\n")
            .write("deleted", "old\n")
            .commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    fn nook(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("nook should run")
    }

    /// Runs nook, which must succeed, and returns the bytes it printed.
    fn bytes(&self, args: &[&str]) -> Vec<u8> {
        let output = self.nook(args);
        assert!(output.status.success(), "{}", stderr_of(&output));
        output.stdout
    }

    fn text(&self, args: &[&str]) -> String {
        String::from_utf8(self.bytes(args)).expect("the output is UTF-8")
    }

    /// Runs nook, which must fail, and returns its error message.
    fn error(&self, args: &[&str]) -> String {
        let output = self.nook(args);
        assert_eq!(output.status.code(), Some(1), "{}", stderr_of(&output));
        assert_eq!(stdout_of(&output), "");
        stderr_of(&output)
    }

    /// Starts nook with its output in a pipe.
    fn spawn(&self, args: &[&str]) -> Child {
        self.command(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("nook should start")
    }

    /// What nook prints when its standard output is a terminal.
    fn in_terminal(&self, args: &[&str]) -> String {
        const END: &str = "<the end>";
        let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("a terminal opens");
        grantpt(&terminal).expect("the terminal is granted");
        unlockpt(&terminal).expect("the terminal is unlocked");
        let name = ptsname(&terminal, Vec::new()).expect("the terminal has a name");
        // Kept open, because the output can be lost when the last one closes.
        let mut inside = OpenOptions::new()
            .read(true)
            .write(true)
            .open(OsStr::from_bytes(name.as_bytes()))
            .expect("the terminal opens");
        let stdout = inside.try_clone().expect("the terminal is cloned");
        let output = self
            .command(args)
            .stdout(stdout)
            .output()
            .expect("nook should run");
        assert!(output.status.success(), "{}", stderr_of(&output));
        inside
            .write_all(END.as_bytes())
            .expect("the end is written");
        let mut outside = File::from(terminal);
        let mut printed = Vec::new();
        let mut buffer = [0; 1024];
        while !printed.ends_with(END.as_bytes()) {
            let read = outside.read(&mut buffer).expect("the terminal is read");
            printed.extend_from_slice(&buffer[..read]);
        }
        let printed = String::from_utf8(printed).expect("the output is UTF-8");
        printed
            .strip_suffix(END)
            .expect("it ends with the end")
            .replace("\r\n", "\n")
    }

    fn state(&self) -> TaskState {
        let nook = NookDir::new(self.home.nook_dir());
        EventStore::open(&nook, &"app".parse().expect("the name is valid"))
            .expect("the store should open")
            .task(TaskId::new(1).expect("the ID is valid"))
            .expect("the task should be read")
            .state
    }

    /// Waits until task 1 has a log of `step`.
    fn wait_for_log(&self, step: &str) {
        wait_until(LONG, || {
            let steps = self.text(&["task", "log", "1"]);
            let found = steps.lines().any(|line| line == step);
            found.then_some(()).ok_or(steps)
        });
    }

    fn create(&self, name: &str) {
        fs::write(self.home.path().join(name), "").expect("the file is written");
    }

    fn log(&self, name: &str) -> PathBuf {
        self.home.nook_dir().join("projects/app/logs/1").join(name)
    }
}

/// Reads up to the first newline.
fn first_line(reader: &mut impl BufRead) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).expect("a line is read");
    line
}

/// What a process prints after `reader` has read its beginning, once it has
/// ended without an error.
fn rest(mut child: Child, mut reader: impl Read) -> Vec<u8> {
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).expect("the output is read");
    assert_quiet_end(&mut child);
    rest
}

fn assert_quiet_end(child: &mut Child) {
    let mut stderr = String::new();
    let pipe = child.stderr.as_mut().expect("the output is a pipe");
    pipe.read_to_string(&mut stderr).expect("stderr is UTF-8");
    let status = child.wait().expect("nook is waited for");
    assert_eq!(stderr, "");
    assert!(status.success(), "{status}");
}

#[test]
fn a_log_is_printed_byte_for_byte_by_the_name_of_the_check() {
    let agent = FakeAgent::new()
        .step(Step::Stdout("from the agent".to_owned()))
        .write("added", "x\n");
    let fixture = Fixture::new(
        &agent,
        &[
            ("fmt", "echo fmt"),
            (
                "unit tests",
                r"printf 'a\377\000\033[31m\r\n\303'; printf 'b\376' >&2",
            ),
            // Not the second check, and a name comes before an ID.
            ("check-2", "echo third"),
        ],
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.bytes(&["run", "a prompt", "--wait"]);

    let assert_logs = || {
        assert_eq!(
            fixture.text(&["task", "log", "1"]),
            "agent\nfmt (check-1)\nunit tests (check-2)\ncheck-2 (check-3)\n"
        );
        for (args, expected) in [
            (&["agent"][..], &b"from the agent"[..]),
            (&["fmt"], b"fmt\n"),
            (&["check-1"], b"fmt\n"),
            (&["fmt", "--stderr"], b""),
            (&["unit tests"], b"a\xff\0\x1b[31m\r\n\xc3"),
            (&["unit tests", "--stderr"], b"b\xfe"),
            (&["unit tests", "--follow"], b"a\xff\0\x1b[31m\r\n\xc3"),
            (&["check-2"], b"third\n"),
        ] {
            let args = [&["task", "log", "1"], args].concat();
            assert_eq!(fixture.bytes(&args), expected, "{args:?}");
        }
    };
    assert_logs();

    fixture.bytes(&["task", "clean", "1"]);
    assert_logs();

    fixture.bytes(&["task", "delete-logs", "1"]);
    assert_eq!(fixture.text(&["task", "log", "1"]), "task 1 has no logs\n");
    let error = fixture.error(&["task", "log", "1", "fmt"]);
    assert!(error.contains("no step of it has a log"), "{error}");
}

#[test]
fn the_logs_of_every_run_can_be_printed_after_a_retry() {
    let says = |text: &str| {
        FakeAgent::new()
            .step(Step::Stdout(format!("agent {text}")))
            .write("added", text)
    };
    // The gate fails, so that the task can be retried.
    let gate = (
        "test",
        "cat added; printf 'error ' >&2; cat added >&2; exit 1",
    );
    let fixture = Fixture::new(&says("one"), &[gate]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"]);
    assert_eq!(fixture.state(), TaskState::Failed);
    let _ = says("two").write_to(fixture.home.path());
    fixture.bytes(&["task", "retry", "1"]);
    wait_until(LONG, || {
        let steps = fixture.text(&["task", "log", "1"]);
        let is_over = steps.contains("run-2/check-1") && fixture.state() == TaskState::Failed;
        is_over.then_some(()).ok_or(steps)
    });

    for (args, expected) in [
        (&["agent"][..], "agent two"),
        (&["agent", "--run", "1"], "agent one"),
        (&["agent", "--run", "2"], "agent two"),
        (&["test"], "two"),
        (&["test", "--run", "1"], "one"),
        (&["test", "--run", "1", "--stderr"], "error one"),
        (&["test", "--run", "1", "--follow"], "one"),
        (&["test", "--run", "2"], "two"),
    ] {
        let args = [&["task", "log", "1"], args].concat();
        assert_eq!(fixture.text(&args), expected, "{args:?}");
    }

    let error = fixture.error(&["task", "log", "1", "agent", "--run", "3"]);
    assert!(
        error.contains("task 1 has no run 3; its runs are: 1, 2"),
        "{error}"
    );
    let error = fixture.error(&["task", "log", "1", "nope", "--run", "1"]);
    assert!(error.contains("no log of \"nope\" in run 1"), "{error}");
    let output = fixture.nook(&["task", "log", "1", "--run", "1"]);
    assert_eq!(output.status.code(), Some(2), "a run needs a step");
}

/// Protects `docs/security-model.md#what-nook-protects`, "Output cannot control your terminal."
#[test]
fn a_terminal_shows_control_characters_escaped() {
    let agent = FakeAgent::new().write("added", "\tx\u{1b}[2J\n");
    let fixture = Fixture::new(
        &agent,
        &[(
            "test",
            r"printf 'a\tb\033[31mred\033]0;title\007\n\377 end'",
        )],
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.bytes(&["run", "a prompt", "--wait"]);

    assert_eq!(
        fixture.in_terminal(&["task", "log", "1", "test"]),
        "a\tb\\u{1b}[31mred\\u{1b}]0;title\\u{7}\n\u{fffd} end"
    );
    let diff = fixture.in_terminal(&["task", "diff", "1"]);
    assert!(diff.ends_with("\n+\tx\\u{1b}[2J\n"), "{diff}");
}

#[test]
fn following_a_log_prints_each_line_as_it_comes_and_ends_with_the_step() {
    let gate = TempHome::new();
    let agent = FakeAgent::new()
        .step(Step::Stdout("first\n".to_owned()))
        .step(Step::WaitForFile(gate.path().join("go-agent")))
        .step(Step::Stdout("last".to_owned()));
    let wait = |name| wait_until_exists(&format!("'{{home}}/{name}'"));
    let slow = format!("echo begin >&2; {}; echo end >&2", wait("go-slow"));
    let fixture = Fixture::new(&agent, &[("slow", &slow), ("next", &wait("go-next"))]);
    let _stop = StopDaemon(&fixture.home);
    fixture.bytes(&["run", "a prompt"]);

    fixture.wait_for_log("agent");
    let mut child = fixture.spawn(&["task", "log", "1", "agent", "--follow"]);
    let mut reader = BufReader::new(child.stdout.take().expect("the output is a pipe"));
    assert_eq!(first_line(&mut reader), "first\n");
    assert_eq!(fixture.state(), TaskState::Running);
    fs::write(gate.path().join("go-agent"), "").expect("the file is written");
    assert_eq!(rest(child, reader), b"last");

    // Not yet ended, so its name comes from its start.
    fixture.wait_for_log("slow (check-1)");
    let mut child = fixture.spawn(&["task", "log", "1", "slow", "--stderr", "--follow"]);
    let mut reader = BufReader::new(child.stdout.take().expect("the output is a pipe"));
    assert_eq!(first_line(&mut reader), "begin\n");
    fixture.create("go-slow");
    assert_eq!(rest(child, reader), b"end\n");
    assert_eq!(fixture.state(), TaskState::Verifying, "the next check runs");
    fixture.create("go-next");
}

#[test]
fn following_a_log_over_the_limit_prints_what_the_file_holds_in_the_end() {
    let fixture = Fixture::new(&FakeAgent::new(), &[("test", "true")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.bytes(&["daemon", "start"]);
    // The test stands in for the daemon, to choose when the file is cut.
    let nook = NookDir::new(fixture.home.nook_dir());
    let project = "app".parse().expect("the name is valid");
    let mut store = EventStore::create(&nook, &project).expect("the store should open");
    let task = store
        .create_task(|id| TaskCreated {
            branch: "nook/1".to_owned(),
            worktree: nook.worktrees(&project).join(id.to_string()),
            state: TaskState::Running,
            reason: "the worktree is ready".to_owned(),
            prompt: None,
            agent: None,
            scope: Vec::new(),
            interactive: false,
            issue: None,
            title: None,
            by_label: false,
            after: Vec::new(),
            blocked_by: Vec::new(),
            priority: Priority::Normal,
            from_file: None,
        })
        .expect("the task should be created");
    let path = fixture.log("agent.stdout");
    fs::create_dir_all(path.parent().expect("it is in a directory")).expect("it is created");
    let settled = usize::try_from(SETTLED).expect("it fits");
    fs::write(&path, vec![b'x'; settled + 100_000]).expect("the log is written");

    let mut child = fixture.spawn(&["task", "log", "1", "agent", "--follow"]);
    let mut reader = BufReader::new(child.stdout.take().expect("the output is a pipe"));
    let mut printed = vec![0; settled];
    reader.read_exact(&mut printed).expect("the output is read");
    let mut file = OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("the log opens");
    file.set_len(SETTLED).expect("the log is cut");
    file.write_all(b"cut off").expect("the log is written");
    let ended = StateChanged::new(
        TaskState::Running,
        Trigger::AgentSucceeded,
        "it exited".to_owned(),
    )
    .expect("the change is allowed");
    store.change_state(task.id, ended).expect("recorded");

    let rest = rest(child, reader);
    // Not `assert_eq!`, which would print all of it.
    assert!(rest == b"cut off", "{} bytes", rest.len());
}

#[test]
fn the_diff_shows_what_the_agent_changed() {
    let agent = FakeAgent::new()
        .write("added", "new\n")
        .write("changed", "one\n2\n")
        .step(Step::delete("deleted"));
    let fixture = Fixture::new(&agent, &[("test", "true")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.bytes(&["run", "a prompt", "--wait"]);
    let blob = |name: &str| fixture.repo.git(&["rev-parse", name]);
    let none = "0".repeat(40);
    let expected = format!(
        "diff --git a/added b/added\nnew file mode 100644\nindex {none}..{}\n\
         --- /dev/null\n+++ b/added\n@@ -0,0 +1 @@\n+new\n\
         diff --git a/changed b/changed\nindex {}..{} 100644\n\
         --- a/changed\n+++ b/changed\n@@ -1,2 +1,2 @@\n one\n-two\n+2\n\
         diff --git a/deleted b/deleted\ndeleted file mode 100644\nindex {}..{none}\n\
         --- a/deleted\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n",
        blob("nook/1:added"),
        blob("HEAD:changed"),
        blob("nook/1:changed"),
        blob("HEAD:deleted"),
    );
    let stat = "changed files (3)\n  +1 -0  added\n  +1 -1  changed\n  +0 -1  deleted\n";

    assert_eq!(fixture.text(&["task", "diff", "1"]), expected);
    assert_eq!(fixture.text(&["task", "diff", "1", "--stat"]), stat);

    fixture.bytes(&["task", "clean", "1"]);
    assert_eq!(fixture.text(&["task", "diff", "1"]), expected);
    assert_eq!(fixture.text(&["task", "diff", "1", "--stat"]), stat);
}

#[test]
fn a_task_that_changed_nothing_has_an_empty_diff() {
    let fixture = Fixture::new(&FakeAgent::new(), &[("test", "true")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"]);
    assert_eq!(fixture.state(), TaskState::NeedsReview);

    assert_eq!(fixture.text(&["task", "diff", "1"]), "");
    assert_eq!(
        fixture.text(&["task", "diff", "1", "--stat"]),
        "no changed files\n"
    );
}

#[test]
fn what_does_not_exist_is_an_error_that_names_the_steps() {
    // The agent fails, so the check does not run and there is no diff.
    let fixture = Fixture::new(&FakeAgent::new().exit(1), &[("test", "true")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "a prompt", "--wait"]);
    assert_eq!(fixture.state(), TaskState::Error);

    for step in ["nope", "test", "check-1", "setup"] {
        for flags in [&[][..], &["--follow"]] {
            let args = [&["task", "log", "1", step], flags].concat();
            let error = fixture.error(&args);
            assert!(
                error.contains(&format!("no log of {step:?}"))
                    && error.contains("the steps with a log are: agent"),
                "{error}"
            );
        }
    }
    for flags in [&[][..], &["--stat"]] {
        let error = fixture.error(&[&["task", "diff", "1"], flags].concat());
        assert!(error.contains("task 1 is error and has no diff"), "{error}");
    }
    for args in [
        &["task", "log", "9"][..],
        &["task", "log", "9", "agent"],
        &["task", "diff", "9"],
    ] {
        let error = fixture.error(args);
        assert!(error.contains("no task 9"), "{error}");
    }
}

#[test]
fn a_reader_that_closes_the_output_early_causes_no_error() {
    // More than a pipe holds.
    let lines = "line\n".repeat(200_000);
    let agent = FakeAgent::new().write("added", &lines);
    let fixture = Fixture::new(&agent, &[("test", "yes | head -c 1000000")]);
    let _stop = StopDaemon(&fixture.home);
    fixture.bytes(&["run", "a prompt", "--wait"]);

    for args in [
        &["task", "log", "1", "test"][..],
        &["task", "log", "1", "test", "--follow"],
        &["task", "diff", "1"],
    ] {
        let mut child = fixture.spawn(args);
        let mut reader = BufReader::new(child.stdout.take().expect("the output is a pipe"));
        assert_ne!(first_line(&mut reader), "");
        drop(reader);
        assert_quiet_end(&mut child);
    }
}
