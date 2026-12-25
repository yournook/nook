//! Tests of the command line and the terminal UI with a daemon whose files they cannot read,
//! as if it ran on another machine.
//!
//! The client has a home of its own, in which there is only a socket. Behind it, the test
//! passes the messages on to the daemon and back, and gives each path of the daemon another
//! name that does not exist. So a client that opens a file of the daemon, looks whether it is
//! there, or runs Git in the repository fails, and the test does too.

mod common;

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;

use common::{LONG, StopDaemon, bash, repo, succeed};
use nook_core::event::{Event, StateChanged};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{
    Cli, FakeCli, FakeGitHub, TempHome, Terminal, TerminalOptions, TestRepo, stdout_of, wait_until,
    wait_until_exists, write_executable,
};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

/// The registered project `app` of a daemon, and a client that shares no file with it.
struct Fixture {
    /// The home on the machine of the daemon.
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
    github: FakeGitHub,
    /// The home on the machine of the client.
    client: TempHome,
    /// How the client gets to know the path of `home`.
    shown: String,
}

impl Fixture {
    /// The gate `lint` fails, which a person has to look at, and `test` passes. An agent
    /// `talker` talks. Nothing is pushed until the user asks.
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        let repo = repo(&home, "repo");
        repo.set_user();
        let talker = home.path().join("talker.sh");
        let end = wait_until_exists(&format!("{}/end", home.path().display()));
        let script = format!("#!/bin/sh\necho talked > talked\necho 'How can I help?'\n{end}\n");
        write_executable(&talker, &script);
        let own = format!("cat >> {}/own-hook", home.path().display());
        let options = agent.configure(home.path(), &own, Path::new(NOOK), true);
        let options: Vec<_> = options.iter().map(|arg| format!("'{arg}', ")).collect();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [{}'--', '{{prompt}}']\n\
             [[agent]]\nname = \"talker\"\ncommand = \"{}\"\n\
             interactive_args = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"lint\"\ncommand = \"echo one warning; echo bad >&2; exit 3\"\n\
             on_fail = \"review\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.path().display(),
            options.concat(),
            talker.display(),
        ));
        repo.commit("add nook.toml");
        github.be_origin_of(&repo);
        home.register_project("app", repo.path());

        let client = TempHome::new();
        // The directory in which the user is has the same place on both machines, but is empty
        // here.
        fs::create_dir(client.path().join("repo")).expect("the directory should be created");
        fs::create_dir(client.nook_dir()).expect("the directory should be created");
        let real = text_of(home.path());
        // As long as the path, so that nothing on a screen moves.
        let (parent, name) = real.rsplit_once('/').expect("the path is absolute");
        let shown = format!("{parent}/{}", "z".repeat(name.len()));
        assert!(!Path::new(&shown).exists());
        relay(&home, &client, &shown);
        Self {
            home,
            repo,
            agent,
            github,
            client,
            shown,
        }
    }

    /// `nook` on the machine of the daemon.
    fn local(&self, args: &[&str]) -> Output {
        let mut command = self.home.command(NOOK);
        command.args(args).current_dir(self.repo.path());
        command.env("SHELL", "/bin/sh");
        command.output().expect("nook should run")
    }

    /// `nook` on the machine of the client.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.client.command(NOOK);
        command.args(args).stdin(Stdio::null());
        command.current_dir(self.client.path().join("repo"));
        command
    }

    /// Runs `nook` on the machine of the client, which must succeed.
    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        succeed(&self.command(args).output().expect("nook should run"))
    }

    /// Starts the daemon on its machine.
    fn daemon(&self) -> StopDaemon<'_> {
        succeed(&self.local(&["daemon", "start"]));
        StopDaemon(&self.home)
    }

    /// Runs a task to its end, whose agent makes two commits.
    #[track_caller]
    fn run_a_task(&self) {
        self.agent.will_call(&[
            bash("echo one > one.txt; git add one.txt; git commit -qm 'Add one'"),
            bash("echo two > two.txt; git add two.txt; git commit -qm 'Add two'"),
        ]);
        let output = self.command(&["run", "--wait", "do it"]).output();
        let printed = stdout_of(&output.expect("nook should run"));
        assert!(printed.contains("needs review"), "{printed}");
    }

    /// Asserts that `nook` says the same on both machines, but for the name of the home.
    #[track_caller]
    fn assert_the_same(&self, args: &[&str]) {
        // How long ago something was can change meanwhile.
        let (here, there) = wait_until(LONG, || {
            let before = self.local(args);
            let there = self.command(args).output().expect("nook should run");
            let after = self.local(args);
            (before == after)
                .then_some((after, there))
                .ok_or("it changes")
        });
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let renamed = |bytes| text(bytes).replace(text_of(self.home.path()), &self.shown);
        assert_eq!(text(&there.stdout), renamed(&here.stdout), "{args:?}");
        assert_eq!(text(&there.stderr), renamed(&here.stderr), "{args:?}");
        assert_eq!(there.status.code(), here.status.code(), "{args:?}");
    }

    fn terminal(&self) -> Terminal {
        let size = TerminalOptions::default().size(45, 154);
        Terminal::spawn(self.command(&[]), &size)
    }
}

fn text_of(path: &Path) -> &str {
    path.to_str().expect("the path is UTF-8")
}

/// Passes on what clients in the home `client` say to the daemon in `home`, and back. The
/// client gets to know the path of `home` as `shown`.
fn relay(home: &TempHome, client: &TempHome, shown: &str) {
    let listener = UnixListener::bind(client.nook_dir().join("daemon.sock"));
    let listener = listener.expect("the socket should bind");
    let daemon = home.nook_dir().join("daemon.sock");
    let real = text_of(home.path()).to_owned();
    let to_daemon = [
        (shown.to_owned(), real.clone()),
        (text_of(client.path()).to_owned(), real.clone()),
    ];
    let to_client = [(real, shown.to_owned())];
    thread::spawn(move || {
        for client in listener.incoming() {
            let client = client.expect("a client should connect");
            let Ok(daemon) = UnixStream::connect(&daemon) else {
                continue;
            };
            let clone = |stream: &UnixStream| stream.try_clone().expect("it is cloned");
            pass_on(clone(&client), clone(&daemon), to_daemon.to_vec());
            pass_on(daemon, client, to_client.to_vec());
        }
    });
}

/// Passes on each line from `from` to `to` with other names, until `from` ends.
fn pass_on(from: UnixStream, mut to: UnixStream, names: Vec<(String, String)>) {
    thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            let mut line = { names.iter() }.fold(line, |line, (old, new)| line.replace(old, new));
            line.push('\n');
            if to.write_all(line.as_bytes()).is_err() {
                break;
            }
        }
        // It fails only if the connection has ended.
        let _ = to.shutdown(Shutdown::Write);
    });
}

#[test]
fn a_command_that_shows_something_says_the_same_on_another_machine() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run_a_task();

    for args in [
        &["status"][..],
        &["status", "--json"],
        &["status", "--closed"],
        &["status", "1"],
        &["status", "1", "--json"],
        &["task", "log", "1"],
        &["task", "log", "1", "agent"],
        &["task", "log", "1", "lint"],
        &["task", "log", "1", "lint", "--stderr"],
        &["task", "log", "1", "lint", "--follow"],
        &["task", "log", "1", "--operations"],
        &["task", "message", "1"],
        &["task", "diff", "1"],
        &["task", "diff", "1", "--stat"],
        &["task", "log", "1", "setup"],
        &["task", "diff", "9"],
    ] {
        fixture.assert_the_same(args);
    }
    let log = fixture.nook(&["task", "log", "1", "lint"]);
    assert_eq!(log, "one warning\n");
    let diff = fixture.nook(&["task", "diff", "1"]);
    assert!(diff.contains("+one") && diff.contains("+two"), "{diff}");
}

#[test]
fn a_command_that_changes_something_works_on_another_machine() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run_a_task();
    let nook = |args: &[&str]| fixture.nook(args);
    let wait_for_run = |number: u32| {
        wait_until(LONG, || {
            let status = nook(&["status", "1"]);
            let is_over = status.starts_with("task 1 needs_review")
                && status.contains(&format!("checks of run {number}\n"));
            is_over.then_some(()).ok_or(status)
        });
    };

    nook(&["task", "recheck", "1"]);
    wait_for_run(2);
    nook(&["task", "reject", "1", "--reason", "no"]);
    nook(&["task", "retry", "1", "--prompt", "again"]);
    wait_for_run(3);
    nook(&["task", "approve", "1"]);
    nook(&["task", "pr", "1"]);
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    nook(&["task", "merge", "1", "--pr", "1"]);
    assert_eq!(fixture.github.merges().len(), 1);

    // The file is one of the client.
    let mut tasks = String::new();
    for (name, after) in [("a", ""), ("b", "after = [\"a\"]\n")] {
        let _ = write!(
            tasks,
            "[[task]]\nname = \"{name}\"\nprompt = \"{name}\"\n{after}"
        );
    }
    fs::write(fixture.client.path().join("repo/tasks.toml"), tasks).expect("it is written");
    nook(&["project", "stop", "app", "--reason", "a pause"]);
    nook(&["run", "--file", "tasks.toml", "--yes"]);
    nook(&["task", "change", "3", "--priority", "low"]);
    nook(&["task", "drop", "3"]);
    nook(&["task", "clean", "2"]);
    nook(&["task", "delete-logs", "--all"]);
    nook(&["project", "start"]);
    let renamed = nook(&["project", "rename", "Shop"]);
    assert_eq!(renamed, "renamed the project \"app\" to \"Shop\"\n");
    // The first is the project of the directory there.
    nook(&["group", "add", "店"]);
    nook(&["group", "rename", "店", "Two"]);
    assert_eq!(nook(&["group", "list"]), "Two: Shop\n");
    let left = nook(&["project", "leave"]);
    assert!(left.contains("removed the group \"Two\""), "{left}");
    nook(&["project", "remove", "Shop"]);

    let output = fixture.command(&["status"]).output();
    let output = output.expect("nook should run");
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    // The path is that of the daemon.
    assert!(
        error.contains(&format!("{}/repo", fixture.shown)),
        "{error}"
    );
    assert!(error.contains("is not registered with nook"), "{error}");
}

#[test]
fn the_details_of_a_task_are_shown_on_another_machine() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run_a_task();
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "? 1 ");
    terminal.send(b"\r");

    terminal.wait_for_text(LONG, "one warning");
    terminal.wait_for_text(LONG, "commits  2");
    for (row, text) in [
        ("every operation", "git commit -qm 'Add one'"),
        ("Add two", "+two"),
        ("one.txt", "+one"),
    ] {
        go_down_to(&terminal, row);
        terminal.wait_for_text(LONG, text);
    }
}

/// Goes down in the details of a task until the row with `text` is chosen.
#[track_caller]
fn go_down_to(terminal: &Terminal, text: &str) {
    // The list is at the left of the text, which changes too.
    let chosen = || {
        let screen = terminal.screen_text();
        let row = screen.lines().find_map(|row| row.split_once("│ ▸ "));
        row.map(|(_, row)| row.split('│').next().unwrap_or_default().to_owned())
    };
    loop {
        let before = wait_until(LONG, || chosen().ok_or("nothing is chosen"));
        if before.contains(text) {
            return;
        }
        terminal.send(b"j");
        // At the last row this waits in vain, and the test fails.
        wait_until(LONG, || match chosen() {
            Some(row) if row != before => Ok(()),
            _ => Err(terminal.screen_text()),
        });
    }
}

/// The checks of a second run of task 1, recorded by the test as if a daemon had stopped during
/// them and the next one ran them again. Nothing in Nook causes that yet.
struct Restarted {
    store: EventStore,
    id: TaskId,
    /// What the first run recorded. The checks of the second one record the same.
    first: Vec<Event>,
    /// The log directory of the second run.
    logs: PathBuf,
}

impl Restarted {
    /// Interrupts the checks while `lint` runs, and lets it run again. Call it while the daemon
    /// runs, because one that starts ends the active tasks.
    fn begin(fixture: &Fixture) -> Self {
        let nook = NookDir::new(fixture.home.nook_dir());
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&nook, &project).expect("the store should open");
        let id = TaskId::new(1).expect("the ID is valid");
        let events = store.events(id).expect("the events are read");
        let mut restarted = Self {
            store,
            id,
            first: events.into_iter().map(|recorded| recorded.event).collect(),
            logs: fixture.home.nook_dir().join("projects/app/logs/1/run-2"),
        };
        restarted.change(TaskState::NeedsReview, Trigger::Recheck);
        restarted.check_until_lint_runs("", "interrupted\n");
        restarted.change(TaskState::Verifying, Trigger::ChecksRestarted);
        restarted.check_until_lint_runs("pass-2/", "warned again\n");
        restarted
    }

    /// Lets `test` pass, which comes first, and `lint` print `text`. Their logs are in `dir`.
    fn check_until_lint_runs(&mut self, dir: &str, text: &str) {
        self.repeat(|event| matches!(event, Event::ChecksPlanned(_)));
        self.repeat(|event| matches!(event, Event::CheckStarted(it) if it.name == "test"));
        self.write(&format!("{dir}check-1"), "tested\n");
        self.repeat(|event| matches!(event, Event::CheckResult(it) if it.name == "test"));
        self.repeat(|event| matches!(event, Event::CheckStarted(it) if it.name == "lint"));
        self.write(&format!("{dir}check-2"), text);
    }

    /// Lets `lint` end as in the first run.
    fn end(&mut self) {
        self.repeat(|event| matches!(event, Event::CheckResult(it) if it.name == "lint"));
        self.repeat(|event| matches!(event, Event::SignalsFound(_)));
        self.change(TaskState::Verifying, Trigger::SignalsFound);
    }

    fn change(&mut self, from: TaskState, trigger: Trigger) {
        let change = StateChanged::new(from, trigger, format!("moved by {trigger}"));
        let change = change.expect("the change is allowed");
        self.store.change_state(self.id, change).expect("recorded");
    }

    /// Records again the event of the first run that `is_it` names.
    #[track_caller]
    fn repeat(&mut self, is_it: impl Fn(&Event) -> bool) {
        let event = self.first.iter().find(|event| is_it(event));
        let (store, id) = (&mut self.store, self.id);
        match event.expect("the first run recorded it").clone() {
            Event::ChecksPlanned(planned) => store.record_checks_planned(id, planned),
            Event::CheckStarted(started) => store.record_check_started(id, started),
            Event::CheckResult(result) => store.record_check(id, result),
            Event::SignalsFound(signals) => store.record_signals(id, signals),
            other => panic!("no check records {other:?}"),
        }
        .expect("recorded");
    }

    /// Adds `text` to the standard output of `step`, and the name of the step to its standard
    /// error.
    fn write(&self, step: &str, text: &str) {
        for (stream, text) in [("stdout", text), ("stderr", &format!("{step}\n"))] {
            let path = self.logs.join(format!("{step}.{stream}"));
            let dir = path.parent().expect("it is in a directory");
            fs::create_dir_all(dir).expect("the directory should be created");
            let file = OpenOptions::new().create(true).append(true).open(&path);
            let written = file.and_then(|mut file| file.write_all(text.as_bytes()));
            written.expect("the log is written");
        }
    }
}

#[test]
fn checks_that_ran_again_after_the_daemon_stopped_are_shown_on_another_machine() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run_a_task();
    let mut restarted = Restarted::begin(&fixture);

    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "do it");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "warned again");
    // The gate still runs, so the terminal UI follows its log.
    restarted.write("pass-2/check-2", "and it goes on\n");
    terminal.wait_for_text(LONG, "and it goes on");
    let screen = terminal.screen_text();
    assert!(!screen.contains("interrupted"), "{screen}");

    restarted.end();
    for args in [
        &["status"][..],
        &["status", "1"],
        &["status", "1", "--json"],
        &["task", "log", "1"],
        &["task", "log", "1", "lint", "--stderr"],
        &["task", "log", "1", "lint", "--follow"],
        &["task", "log", "1", "lint", "--run", "1"],
    ] {
        fixture.assert_the_same(args);
    }
    let listed = fixture.nook(&["task", "log", "1"]);
    let again = "test (run-2/pass-2/check-1)\nlint (run-2/pass-2/check-2)\n";
    assert!(listed.ends_with(again), "{listed}");
    assert!(!listed.contains("(run-2/check-"), "{listed}");
    for (step, expected) in [
        ("lint", "warned again\nand it goes on\n"),
        ("run-2/pass-2/check-2", "warned again\nand it goes on\n"),
        ("test", "tested\n"),
        ("check-2", "one warning\n"),
    ] {
        let log = fixture.nook(&["task", "log", "1", step]);
        assert_eq!(log, expected, "{step}");
    }
}

#[test]
fn a_project_is_added_tried_and_renamed_on_another_machine() {
    let fixture = Fixture::new();
    let shop = TestRepo::init(fixture.home.path().join("code/shop"));
    shop.write("Cargo.toml", "").commit("init");
    // What the gates of a Rust project run.
    let bin = fixture.home.path().join("bin");
    fs::create_dir(&bin).expect("the directory should be created");
    write_executable(&bin.join("cargo"), "#!/bin/sh\necho a warning\nexit 1\n");
    let settings = format!("[env]\nPATH = \"{}:/usr/bin:/bin\"\n", bin.display());
    fs::write(fixture.home.nook_dir().join("nook.toml"), settings).expect("it is written");
    let _stop = fixture.daemon();
    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "No open tasks.");

    terminal.send(b"w");
    terminal.send(b"n");
    // The home is that of the daemon.
    terminal.wait_for_text(LONG, "~/code/shop");
    for key in "shop".chars() {
        terminal.send(key.to_string().as_bytes());
    }
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Nook recognized Rust");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Try the gates?");
    assert!(shop.path().join("nook.toml").exists());
    terminal.send(b"y");
    terminal.wait_for_text(LONG, "a warning");
    terminal.wait_for_text(LONG, "What does not pass now fails in every task");
    terminal.esc_until_gone(LONG, "a warning");

    terminal.send(b"w");
    terminal.send(b"e");
    terminal.wait_for_text(LONG, "Project shop");
    terminal.send(b"s\r");
    terminal.wait_for_text(LONG, "The project is now called shops.");
}

#[test]
fn a_task_is_resumed_on_another_machine_and_retried_once_its_record_is_gone() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    fixture.run_a_task();
    let reject = |why| succeed(&fixture.local(&["task", "reject", "1", "--reason", why]));
    let nook = NookDir::new(fixture.home.nook_dir());
    let store = EventStore::open(&nook, &"app".parse().unwrap()).expect("the store should open");
    let task = TaskId::new(1).unwrap();
    let ran = |runs| {
        wait_until(LONG, || {
            let task = store.task(task).expect("the task is there");
            let is_done = task.runs == runs && task.state == TaskState::NeedsReview;
            is_done.then_some(()).ok_or((task.state, task.runs))
        });
    };
    let terminal = fixture.terminal();

    reject("too slow");
    terminal.wait_for_text(LONG, "too slow");
    fixture.agent.will_call(&[bash("echo x > three.txt")]);
    terminal.send(b"tKeep the name");
    terminal.wait_for_text(LONG, "The conversation goes on: the agent remembers it.");
    terminal.wait_for_text(LONG, "Keep the name");
    terminal.send(b"\r");
    ran(2);
    let remembered = fixture.agent.remembered();
    assert_eq!(remembered.len(), 2, "{remembered:?}");
    assert!(remembered[1].contains("Keep the name"), "{remembered:?}");

    reject("too long");
    terminal.wait_for_text(LONG, "too long");
    let events = store.events(task).expect("the events are read");
    let record = events.into_iter().rev().find_map(|it| match it.event {
        Event::SessionReported(reported) => reported.transcript,
        _ => None,
    });
    fs::remove_file(record.expect("the agent named a file")).expect("there was a record");
    fixture.agent.will_call(&[bash("echo x > four.txt")]);
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "It cannot be resumed: the record of its last");
    terminal.wait_for_text(LONG, "The last attempt was rejected: too long");
    terminal.send(b"\r");
    ran(3);
    assert_eq!(fixture.agent.remembered().len(), 1);
}

#[test]
fn a_conversation_goes_only_through_the_connection() {
    let fixture = Fixture::new();
    let _stop = fixture.daemon();
    let run = fixture.command(&["run", "--interactive", "--agent", "talker", "hello"]);
    let mut attached = Terminal::spawn(run, &TerminalOptions::default());
    attached.wait_for_text(LONG, "How can I help?");
    attached.send(b"\x07q");
    attached.wait_for_exit(LONG);

    let terminal = fixture.terminal();
    terminal.wait_for_text(LONG, "hello");
    terminal.send(b"i");
    terminal.wait_for_text(LONG, "How can I help?");
    // What it has changed, which is in a worktree of the daemon.
    terminal.send(b"\x07d");
    terminal.wait_for_text(LONG, "+talked");
    fs::write(fixture.home.path().join("end"), "").expect("the file is written");
    terminal.wait_for_text(LONG, "the conversation has ended");

    // The client has written nothing but what is its own.
    let files = fs::read_dir(fixture.client.nook_dir()).expect("the directory is read");
    let mut files: Vec<_> = files.map(|file| file.unwrap().file_name()).collect();
    files.sort();
    assert_eq!(files, ["daemon.sock", "last-project"]);
}
