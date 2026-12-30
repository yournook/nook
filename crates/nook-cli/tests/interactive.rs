//! Tests of `nook run --interactive` and `nook task attach`, through the binary,
//! the daemon, and a terminal.

mod common;

use std::ffi::OsStr;
use std::fs;
use std::num::NonZeroU16;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime};

use common::{LONG, StopDaemon, is_alive, pid_in_lock, project};
use nook_client::{Attempt, Connection, Subscription};
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::repository::changes::ChangesSoFar;
use nook_core::run::terminal::TerminalSize;
use nook_core::service::protocol::{Request, Response, SessionOutput};
use nook_core::service::scheduler::{NewTask, Work};
use nook_core::system::paths::NookDir;
use nook_protocol::event::Event;
use nook_test_support::{
    Modes, SettingsRecord, TempHome, Terminal, TerminalOptions, TestRepo, keep_printing,
    run_until_stopped, stderr_of, test_is_there, wait_for_window_size, wait_until,
    wait_until_exists, wait_until_written, wait_while_exists, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

const INTERACTIVE: &str = "interactive_args = [\"--task={prompt}\", \"chat\"]\n";
const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"test -e added\"\n";

/// Reads one line, writes it to `added`, and exits.
const READS_A_LINE: &str = "test -t 0 && test -t 1 && test -t 2\n\
                            printf 'say something: '\n\
                            read -r line\n\
                            echo \"$line\" > added\n";

/// Runs until it is stopped, with a job in the group of the agent and one that a
/// shell with job control put in a group of its own, which ignores the hangup.
/// Neither ends by itself.
fn leaves_jobs() -> String {
    let runs = run_until_stopped();
    format!(
        "{runs} & echo $! > \"$records/child\"\n\
         export runs=\"exec {runs}\"\n\
         bash -c 'set -m; (trap \"\" HUP TERM; eval \"$runs\") & echo $! > \"$1/job\"' \
         bash \"$records\"\n\
         echo $$ > \"$records/agent\"\n\
         echo waiting\n{runs}\n"
    )
}

/// The registered project `app`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `script` is what the agent runs. `$records` in it is a directory outside of
    /// the worktree. `config` continues the `[[agent]]` entry of `nook.toml`.
    fn new(script: &str, config: &str) -> Self {
        let home = TempHome::new();
        let agent = home.path().join("agent.sh");
        let records = home.path().join("records");
        fs::create_dir(&records).expect("the directory should be created");
        write_executable(
            &agent,
            &format!(
                "#!/bin/sh\nset -eu\nrecords='{}'\n{script}",
                records.display()
            ),
        );
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n{config}",
            agent.display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(self.repo.path());
        command
    }

    /// Runs `nook` with `args` on a new terminal.
    fn terminal(&self, args: &[&str]) -> Terminal {
        Terminal::spawn(self.command(args), &TerminalOptions::default())
    }

    fn store(&self) -> EventStore {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    fn task(&self) -> Task {
        self.store().task(id()).expect("the task should be read")
    }

    fn wait_until_finished(&self) -> Task {
        wait_until(LONG, || {
            let task = self.task();
            let now = task.state;
            now.is_finished().then_some(task).ok_or(now)
        })
    }

    /// Waits until the task has ended as `state`, and returns the reason.
    #[track_caller]
    fn wait_for_end(&self, state: TaskState) -> String {
        let task = self.wait_until_finished();
        assert_eq!(task.state, state, "{}", task.reason);
        task.reason
    }

    fn worktree(&self) -> PathBuf {
        self.home.nook_dir().join("worktrees/app/nook-1")
    }

    fn record(&self, name: &str) -> PathBuf {
        self.home.path().join("records").join(name)
    }

    fn log(&self) -> Vec<u8> {
        let log = self
            .home
            .nook_dir()
            .join("projects/app/logs/1/agent.stdout");
        fs::read(log).expect("the log should be read")
    }

    fn connection(&self) -> Connection {
        match nook_client::attempt(NookDir::new(self.home.nook_dir())) {
            Ok(Attempt::Ready(connection)) => connection,
            _ => panic!("the daemon should answer"),
        }
    }

    /// Starts an interactive task without a terminal.
    fn start(&self) {
        // Starts the daemon.
        let status = self.command(&["status"]).output().expect("nook should run");
        assert!(status.status.success(), "{status:?}");
        let run = Request::Run(NewTask::new(project(), Work::Conversation(None)));
        match self.connection().request(&run) {
            Ok(Response::Task(task)) => assert_eq!(task.id, id()),
            other => panic!("expected a task, got {other:?}"),
        }
    }

    /// Waits until the agent has written the record `name`. Until then, the size of
    /// the terminal changes all the time, so that a short timeout does not end an
    /// agent that a busy machine starts slowly.
    fn keep_active_until(&self, name: &str) {
        let (_session, writer) = self
            .connection()
            .attach(project(), id(), size(24, 80))
            .expect("the request is sent");
        let mut rows = 24;
        wait_until(LONG, || {
            rows = if rows == 24 { 25 } else { 24 };
            writer.resize(size(rows, 80)).expect("the size is sent");
            self.record(name).exists().then_some(()).ok_or("no record")
        });
    }

    /// The processes of [`leaves_jobs`], once all of them run.
    fn jobs(&self) -> Vec<Pid> {
        ["child", "job", "agent"]
            .map(|name| {
                wait_until(LONG, || {
                    fs::read_to_string(self.record(name))
                        .ok()
                        .and_then(|text| Pid::from_raw(text.trim().parse().ok()?))
                        .ok_or("it has not started")
                })
            })
            .to_vec()
    }
}

fn id() -> TaskId {
    TaskId::new(1).expect("the ID is valid")
}

fn size(rows: u16, cols: u16) -> TerminalSize {
    let length = |length| NonZeroU16::new(length).expect("a size is not 0");
    TerminalSize {
        rows: length(rows),
        cols: length(cols),
    }
}

/// Reads the output of a session until `until` is in it.
fn read_until(session: &mut Subscription, until: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    while !output.windows(until.len()).any(|bytes| bytes == until) {
        match session.next() {
            Ok(Response::SessionOutput(SessionOutput { bytes })) => output.extend(bytes),
            Ok(Response::SessionResized(_)) => {}
            other => panic!("the session ended: {other:?} after {output:?}"),
        }
    }
    output
}

#[track_caller]
fn assert_all_gone(processes: &[Pid]) {
    wait_until(LONG, || {
        let left: Vec<&Pid> = processes.iter().filter(|pid| is_alive(**pid)).collect();
        if left.is_empty() { Ok(()) } else { Err(left) }
    });
}

#[test]
fn the_agent_reads_a_line_on_a_terminal_and_its_change_is_committed_and_checked() {
    let script = format!("echo \"$@\" > \"$records/args\"\n{READS_A_LINE}");
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let settings = SettingsRecord::new(&fixture.home.path().join("settings"));
    let command = settings.wrap(&fixture.command(&["run", "--interactive", "fix it"]));
    let mut terminal = Terminal::spawn(command, &TerminalOptions::default());

    terminal.wait_for_text(LONG, "say something: ");
    assert!(terminal.modes().alternate_screen);
    terminal.send(b"hello\r");
    terminal.wait_for_exit(LONG);

    assert_eq!(settings.exit_code(), 0, "{}", terminal.screen_text());
    assert_eq!(settings.after(), settings.before());
    assert_eq!(terminal.modes(), Modes::PLAIN);
    terminal.wait_for_text(LONG, "the session has ended; task 1 is ");
    fixture.wait_for_end(TaskState::Passed);
    let show = ["show", "nook/1:added"];
    assert_eq!(fixture.repo.git(&show).trim(), "hello");
    let args = fs::read_to_string(fixture.record("args")).expect("it was written");
    assert_eq!(args, "--task=fix it chat\n");
    let log = String::from_utf8(fixture.log()).expect("it is UTF-8");
    assert!(log.starts_with("say something: hello"), "{log:?}");
}

#[test]
fn the_scope_also_applies_to_a_task_with_an_interactive_agent() {
    let fixture = Fixture::new("touch added\n", &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.terminal(&["run", "--interactive", "--scope", "src/**"]);

    terminal.wait_for_exit(LONG);

    let reason = fixture.wait_for_end(TaskState::NeedsReview);
    assert!(
        reason.contains("added changed (outside the scope src/**)"),
        "{reason}"
    );
}

#[test]
fn without_a_prompt_the_arguments_that_contain_it_are_left_out() {
    let script = "printf '%s\\n' \"$#\" \"$@\" > \"$records/args\"\ntouch added\n";
    let fixture = Fixture::new(script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);

    fixture.start();

    fixture.wait_for_end(TaskState::Passed);
    let args = fs::read_to_string(fixture.record("args")).expect("it was written");
    assert_eq!(args, "1\nchat\n");
    let events = fixture.store().events(id()).expect("the events are read");
    assert!(
        events
            .iter()
            .all(|recorded| !matches!(recorded.event, Event::AgentPrompted(_))),
        "{events:?}"
    );
}

#[test]
fn the_agent_goes_on_without_a_client_and_a_later_one_gets_the_same_screen() {
    // Drawn over several messages, with colors, a moved cursor and cleared parts.
    let script = format!(
        "printf '\\033[2J\\033[3;5H\\033[31mred\\033[m first'\n{}\n\
         printf '\\033[3;9Hsecond\\033[5;1H\\033[7mdone\\033[m> '\n\
         read -r line\n\
         echo \"$line\" > added\n",
        wait_until_exists("\"$records/detached\"")
    );
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    // Larger than the others, so the size changes during the session.
    let mut first = Terminal::spawn(
        fixture.command(&["run", "--interactive"]),
        &TerminalOptions::default().size(40, 120),
    );
    first.wait_for_text(LONG, "red first");
    let staying = fixture.terminal(&["task", "attach", "1"]);
    staying.wait_for_text(LONG, "red first");

    first.send(b"\x07q");
    assert!(first.wait_for_exit(LONG).success());
    first.wait_for_text(LONG, "left the agent of task 1, which goes on");
    assert_eq!(fixture.task().state, TaskState::Running);
    fs::write(fixture.record("detached"), "").expect("the file is written");
    staying.wait_for_text(LONG, "done> ");
    let mut second = fixture.terminal(&["task", "attach", "1"]);
    second.wait_for_text(LONG, "done> ");

    let drawn = |terminal: &Terminal| {
        terminal.with_screen(|screen| (screen.contents_formatted(), screen.cursor_position()))
    };
    wait_until(LONG, || {
        let (second, staying) = (drawn(&second), drawn(&staying));
        if second == staying {
            Ok(())
        } else {
            Err((second, staying))
        }
    });

    second.send(b"bye\r");
    assert!(second.wait_for_exit(LONG).success());
    fixture.wait_for_end(TaskState::Passed);
}

#[test]
fn the_agent_gets_the_term_of_its_terminal_whatever_the_project_sets() {
    let script = "env | grep -E '^(FROM_PROJECT|TERM)=' | sort > \"$records/variables\"\n\
                  touch added\n";
    for (env, expected) in [
        ("", "TERM=xterm-256color\n"),
        (
            "[env]\nFROM_PROJECT = \"yes\"\n",
            "FROM_PROJECT=yes\nTERM=xterm-256color\n",
        ),
        (
            "[env]\nFROM_PROJECT = \"yes\"\nTERM = \"dumb\"\n",
            "FROM_PROJECT=yes\nTERM=xterm-256color\n",
        ),
    ] {
        let fixture = Fixture::new(script, &format!("{INTERACTIVE}{PASSING}{env}"));
        let _stop = StopDaemon(&fixture.home);

        fixture.start();

        fixture.wait_for_end(TaskState::Passed);
        let variables = fs::read_to_string(fixture.record("variables")).expect("it was written");
        assert_eq!(variables, expected, "with {env:?}");
    }
}

#[test]
fn the_agent_gets_the_size_of_the_window_and_its_changes() {
    let script = format!(
        "{}\necho 'first size'\n{}\necho 'second size'\nread -r line\ntouch added\n",
        wait_for_window_size(30, 90),
        wait_for_window_size(20, 60)
    );
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let options = TerminalOptions::default().size(30, 90);
    let mut terminal = Terminal::spawn(fixture.command(&["run", "--interactive"]), &options);

    terminal.wait_for_text(LONG, "first size");
    terminal.resize(20, 60);
    terminal.wait_for_text(LONG, "second size");

    terminal.send(b"\r");
    assert!(terminal.wait_for_exit(LONG).success());
    fixture.wait_for_end(TaskState::Passed);
}

#[test]
fn bytes_that_are_not_utf_8_arrive_unchanged_in_both_directions() {
    let script = "stty raw -echo\n\
                  printf 'ready'\n\
                  head -c 6 > added\n\
                  printf '\\377\\000\\200\\r\\303end'\n\
                  head -c 1 > /dev/null\n";
    let fixture = Fixture::new(script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    let (mut session, writer) = fixture
        .connection()
        .attach(project(), id(), size(24, 80))
        .expect("the request is sent");

    read_until(&mut session, b"ready");
    let sent = b"\xfe\x00\x03\x80\n\xc3";
    writer.input(sent).expect("the input is sent");
    let output = read_until(&mut session, b"end");

    assert_eq!(output, b"\xff\x00\x80\r\xc3end");
    writer.input(b"x").expect("the input is sent");
    fixture.wait_for_end(TaskState::Passed);
    let got = fs::read(fixture.worktree().join("added")).expect("it was written");
    assert_eq!(got, sent);
    assert!(fixture.log().ends_with(&output));
}

#[test]
fn a_client_that_leaves_right_after_typing_still_reaches_the_agent() {
    let fixture = Fixture::new(READS_A_LINE, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    let (mut session, writer) = fixture
        .connection()
        .attach(project(), id(), size(24, 80))
        .expect("the request is sent");
    read_until(&mut session, b"say something: ");

    writer.input(b"typed\r").expect("the input is sent");
    writer.detach();

    fixture.wait_for_end(TaskState::Passed);
}

/// A daemon that does nothing until this is dropped.
struct HeldUp(Pid);

impl HeldUp {
    fn new(daemon: Pid) -> Self {
        kill_process(daemon, Signal::STOP).expect("the signal is sent");
        let held_up = Self(daemon);
        wait_until(LONG, || {
            let pid = daemon.as_raw_nonzero().to_string();
            let mut ps = Command::new("ps");
            let output = ps.args(["-o", "stat=", "-p", &pid]).output();
            let state = output.expect("ps should run").stdout;
            state.starts_with(b"T").then_some(()).ok_or(state)
        });
        held_up
    }
}

impl Drop for HeldUp {
    fn drop(&mut self) {
        // It may have ended.
        let _ = kill_process(self.0, Signal::CONT);
    }
}

/// Waits for as long as macOS keeps the output of a program that has ended on a
/// terminal that nobody reads. This program is on such a terminal, and it can end only
/// when its output is thrown away. Linux keeps the output, so there it ends at once.
fn wait_until_unread_output_is_lost() {
    let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("a terminal opens");
    grantpt(&terminal).expect("the terminal is granted");
    unlockpt(&terminal).expect("the terminal is unlocked");
    let name = ptsname(&terminal, Vec::new()).expect("the terminal has a name");
    let inside = fs::File::options()
        .write(true)
        .open(OsStr::from_bytes(name.as_bytes()))
        .expect("the terminal opens");
    let mut unread = Command::new("echo")
        .arg("unread")
        .stdout(inside)
        .spawn()
        .expect("echo should start");
    wait_until(LONG, || {
        let status = unread.try_wait().expect("echo can be waited for");
        status.ok_or("echo has not ended")
    });
}

#[test]
fn the_last_output_of_an_agent_is_kept_however_late_the_daemon_reads_it() {
    let fixture = Fixture::new("", "");
    // Without any `sh`: once one has run on a terminal of macOS, the end of the agent
    // waits for the reader, and nothing is lost in any case.
    let agent = fixture.home.path().join("agent.pl");
    let script = format!(
        "$| = 1;\n\
         open(my $added, '>', 'added') or die;\n\
         print 'ready';\n\
         until (-e '{}') {{ kill(0, {}) or die; select(undef, undef, undef, 0.02); }}\n\
         print 'last words';\n\
         open(my $printed, '>', '{}') or die;\n",
        fixture.record("go").display(),
        std::process::id(),
        fixture.record("printed").display()
    );
    fs::write(&agent, script).expect("the script is written");
    fixture.repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"perl\"\ninteractive_args = [\"{}\"]\n{PASSING}",
        agent.display()
    ));
    fixture.repo.commit("use an agent in Perl");
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    let (mut session, _writer) = fixture
        .connection()
        .attach(project(), id(), size(24, 80))
        .expect("the request is sent");
    read_until(&mut session, b"ready");

    let held_up = HeldUp::new(pid_in_lock(&fixture.home).expect("the daemon runs"));
    fs::write(fixture.record("go"), "").expect("the file is written");
    wait_until(LONG, || {
        let printed = fixture.record("printed").exists();
        printed.then_some(()).ok_or("nothing is printed")
    });
    wait_until_unread_output_is_lost();
    drop(held_up);

    fixture.wait_for_end(TaskState::Passed);
    let log = String::from_utf8(fixture.log()).expect("it is UTF-8");
    assert!(log.ends_with("last words"), "{log:?}");
    read_until(&mut session, b"last words");
}

/// Pastes more than the agent, which reads nothing, and the daemon take. Then the
/// client has to end by `leave`, and the terminal has to be given back.
#[track_caller]
fn assert_can_leave_a_busy_agent(leave: impl FnOnce(&Terminal)) {
    let script = format!("echo waiting\n{}\n", run_until_stopped());
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.terminal(&["run", "--interactive"]);
    terminal.wait_for_text(LONG, "waiting");

    terminal.send(&vec![b'x'; 1_000_000]);
    leave(&terminal);

    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "left the agent of task 1");
    assert_eq!(terminal.modes(), Modes::PLAIN);
    assert_eq!(fixture.task().state, TaskState::Running);
}

#[test]
fn the_keys_to_leave_work_while_the_agent_does_not_read() {
    assert_can_leave_a_busy_agent(|terminal| terminal.send(b"\x07q"));
}

#[test]
fn a_signal_ends_the_client_while_the_agent_does_not_read() {
    assert_can_leave_a_busy_agent(|terminal| {
        let client = Pid::from_raw(terminal.pid().cast_signed()).expect("the pid is valid");
        kill_process(client, Signal::TERM).expect("the signal is sent");
    });
}

/// On Linux, a process that has exited stays in its session until its parent reaps
/// it. The parent here has left the session, so nook does not stop it.
#[test]
fn a_job_that_nobody_reaps_does_not_spoil_a_session() {
    let script = format!(
        "export runs=\"exec {}\"\n\
         perl -e 'use POSIX; if (!fork) {{ setpgid(0, 0); exec $ENV{{runs}} }} \
         setsid(); open(F, q(>), $ARGV[0]); print F $$; close F; exec $ENV{{runs}}' \
         \"$records/parent\" &\n{}\n\
         touch added\n",
        run_until_stopped(),
        wait_until_written("\"$records/parent\"")
    );
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);

    fixture.start();

    let task = fixture.wait_until_finished();
    let parent = fs::read_to_string(fixture.record("parent")).expect("it was written");
    let parent = Pid::from_raw(parent.parse().expect("it is a number")).expect("it is valid");
    kill_process(parent, Signal::KILL).expect("it has left the session, so it still runs");
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

#[test]
fn stopping_the_task_stops_every_process_of_the_session() {
    let fixture = Fixture::new(&leaves_jobs(), &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.terminal(&["run", "--interactive"]);
    terminal.wait_for_text(LONG, "waiting");
    let jobs = fixture.jobs();

    let stop = fixture.command(&["task", "stop", "1"]).output();

    assert!(stop.expect("nook should run").status.success());
    assert_all_gone(&jobs);
    let reason = fixture.wait_for_end(TaskState::Error);
    assert_eq!(reason, "the agent was interrupted by the user");
    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "the session has ended; task 1 is error");
    assert_eq!(terminal.modes(), Modes::PLAIN);
}

#[test]
fn finishing_a_session_stops_its_processes_and_goes_on_to_the_checks() {
    // Exits with another code than 0 when it is told to end.
    let script = format!("touch added\n{}", leaves_jobs());
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.terminal(&["run", "--interactive"]);
    terminal.wait_for_text(LONG, "waiting");
    let jobs = fixture.jobs();
    let finish = || {
        let finish = Request::FinishSession {
            project: project(),
            task: id(),
        };
        fixture.connection().request(&finish).expect("it answers")
    };

    assert_eq!(finish(), Response::FinishRequested);

    fixture.wait_for_end(TaskState::Passed);
    assert_all_gone(&jobs);
    assert!(terminal.wait_for_exit(LONG).success());
    let events = fixture.store().events(id()).expect("the events are read");
    let reasons = events.iter().filter_map(|recorded| match &recorded.event {
        Event::StateChanged(change) => Some(change.reason.as_str()),
        _ => None,
    });
    let reasons: Vec<&str> = reasons.collect();
    assert!(
        reasons.contains(&"the user finished the conversation"),
        "{reasons:?}"
    );
    let Response::Error { message, .. } = finish() else {
        panic!("a session that has ended cannot be finished");
    };
    assert_eq!(message, "task 1 is passed; no session runs");
}

/// Asks what the agent has changed, and returns the number of the computation and the
/// changes, if they are not those of the computation `known`.
fn changes(fixture: &Fixture, known: Option<u64>) -> (u64, Option<ChangesSoFar>) {
    let show = Request::ShowChanges {
        project: project(),
        task: id(),
        known,
    };
    match fixture.connection().request(&show).expect("it answers") {
        Response::Changes {
            computation,
            changes,
        } => (computation, changes),
        other => panic!("{other:?}"),
    }
}

/// What `git` with `args` says in the worktree of the task.
fn git_in_worktree(fixture: &Fixture, args: &[&str]) -> String {
    let mut command = Command::new("git");
    let output = command.arg("-C").arg(fixture.worktree()).args(args);
    let output = output.output().expect("git should run");
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).expect("it is UTF-8")
}

/// The path, the time of the last change, and the content of each file below `dir`.
fn files_below(dir: &Path) -> Vec<(PathBuf, SystemTime, Vec<u8>)> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir).expect("the directory is read") {
        let path = entry.expect("the entry is read").path();
        let metadata = fs::symlink_metadata(&path).expect("the file is there");
        if metadata.is_dir() {
            all.extend(files_below(&path));
        } else {
            let content = fs::read(&path).expect("the file is read");
            let at = metadata.modified().expect("the time is known");
            all.push((path, at, content));
        }
    }
    all.sort();
    all
}

#[test]
fn the_changes_of_an_agent_are_found_while_it_runs_and_nothing_is_touched() {
    // Does one thing for each line that it reads.
    let script = "step() { echo \"$1 done\"; read -r line; }\n\
                  step start\n\
                  echo new > added; echo out > ignored; step write\n\
                  git add added; git commit -q -m one; step commit\n\
                  rm nook.toml; echo more >> added; mkdir d; echo 1 > d/a; echo 2 > d/b; step more\n\
                  git checkout -q HEAD -- nook.toml; rm -r d; step less\n";
    let fixture = Fixture::new(script, &format!("{INTERACTIVE}{PASSING}"));
    fixture.repo.write(".gitignore", "ignored\n");
    fixture.repo.commit("ignore a file");
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    let (mut session, writer) = fixture
        .connection()
        .attach(project(), id(), size(24, 80))
        .expect("the request is sent");
    // The branch, the index, and the objects are all there.
    let touched = || {
        let of_worktree = git_in_worktree(&fixture, &["rev-parse", "--absolute-git-dir"]);
        [
            files_below(&fixture.worktree()),
            files_below(of_worktree.trim().as_ref()),
            files_below(&fixture.repo.path().join(".git")),
        ]
    };

    for (step, expected) in [
        ("start", &[][..]),
        ("write", &["added"]),
        ("commit", &["added"]),
        ("more", &["added", "d/a", "d/b", "nook.toml"]),
        ("less", &["added"]),
    ] {
        read_until(&mut session, format!("{step} done").as_bytes());
        let before = touched();
        let (asked, _) = changes(&fixture, None);
        wait_until(LONG, || {
            // The answer can still be from before the step.
            let (computation, found) = changes(&fixture, None);
            let found = found.expect("nothing is known");
            let paths: Vec<&str> = found.files.iter().map(|file| file.path.as_str()).collect();
            let is_new = computation > asked && paths == expected;
            is_new.then_some(()).ok_or((step, computation, found))
        });
        assert_eq!(touched(), before, "{step}");
        writer.input(b"\r").expect("the input is sent");
    }

    fixture.wait_for_end(TaskState::Passed);
}

#[test]
fn an_agent_that_never_rests_is_not_disturbed_and_seldom_looked_at() {
    // Any of these commands fails if something else holds the lock of the index.
    let script = format!(
        "count=0\n\
         while [ ! -e \"$records/end\" ]; do\n\
         {test_is_there} || exit 1\n\
         count=$((count + 1)); echo $count > added; echo $count > \"new-$count\"\n\
         git add --all; git commit -q -m \"$count\"; git status > \"$records/status\"\n\
         rm \"new-$count\"; git checkout -q -- .\n\
         done\n\
         echo $count > \"$records/count\"\n",
        test_is_there = test_is_there()
    );
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    wait_until(LONG, || {
        let added = fs::read(fixture.worktree().join("added"));
        added.map_err(|error| error.kind())
    });

    let began = Instant::now();
    let (mut last, mut questions, mut differing) = (0, 0, 0);
    // Until there were computations while the agent worked, and many questions for each of them. How
    // long that takes depends on the machine.
    while last < 4 || questions <= 10 * last {
        // Two clients, of which one knows the last answer.
        (last, _) = changes(&fixture, None);
        let (computation, found) = changes(&fixture, Some(last));
        differing += u64::from(found.is_some());
        last = computation;
        questions += 2;

        // Before the first question, nothing was computed.
        let bound = began.elapsed().as_secs() + 1;
        assert!(last <= bound, "{last} computations in {bound} seconds");
        let is_late = began.elapsed() > LONG * 2;
        assert!(!is_late, "{last} computations for {questions} questions");
    }
    fs::write(fixture.record("end"), "").expect("the record is written");

    assert!(differing < last, "{differing} of {last}");
    fixture.wait_for_end(TaskState::Passed);
    let count = fs::read_to_string(fixture.record("count")).expect("the agent has ended well");
    let commits = fixture.repo.git(&["rev-list", "--count", "main..nook/1"]);
    let commits: u64 = commits.trim().parse().expect("it is a number");
    let of_agent: u64 = count.trim().parse().expect("it is a number");
    assert!(
        [of_agent, of_agent + 1].contains(&commits),
        "{commits} of {of_agent}"
    );
    fixture.repo.git(&["fsck", "--strict"]);
}

#[test]
fn the_timeout_stops_every_process_of_the_session() {
    let config = format!("timeout = \"2s\"\n{INTERACTIVE}{PASSING}");
    let fixture = Fixture::new(&leaves_jobs(), &config);
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    fixture.keep_active_until("agent");
    let jobs = fixture.jobs();

    let reason = fixture.wait_for_end(TaskState::Error);

    assert_eq!(
        reason,
        "the agent timed out after 2s without input or output"
    );
    assert_all_gone(&jobs);
}

#[test]
fn an_agent_that_goes_on_printing_does_not_time_out() {
    // Runs for longer than the timeout.
    let script = format!(
        "touch \"$records/started\"\n{}\ntouch added\n",
        keep_printing("still here\n", 50)
    );
    let config = format!("timeout = \"4s\"\n{INTERACTIVE}{PASSING}");
    let fixture = Fixture::new(&script, &config);
    let _stop = StopDaemon(&fixture.home);

    fixture.start();
    fixture.keep_active_until("started");

    fixture.wait_for_end(TaskState::Passed);
}

#[test]
fn stopping_the_daemon_stops_every_process_of_the_session() {
    let fixture = Fixture::new(&leaves_jobs(), &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.terminal(&["run", "--interactive"]);
    terminal.wait_for_text(LONG, "waiting");
    let jobs = fixture.jobs();
    let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");

    kill_process(daemon, Signal::TERM).expect("the signal is sent");

    assert_all_gone(&[daemon]);
    assert_all_gone(&jobs);
    assert_eq!(fixture.task().state, TaskState::Error);
    terminal.wait_for_exit(LONG);
    assert_eq!(terminal.modes(), Modes::PLAIN);
}

#[test]
fn an_agent_that_exits_with_code_0_because_the_daemon_stops_has_not_succeeded() {
    let script = format!(
        "trap 'exit 0' TERM\n{} &\necho > \"$records/agent\"\nwait\n",
        run_until_stopped()
    );
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    wait_until(LONG, || {
        fixture.record("agent").exists().then_some(()).ok_or("")
    });
    let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");

    kill_process(daemon, Signal::TERM).expect("the signal is sent");

    assert_all_gone(&[daemon]);
    let reason = fixture.wait_for_end(TaskState::Error);
    assert_eq!(reason, "the daemon stopped while the agent ran");
}

#[test]
fn a_daemon_that_was_killed_leaves_no_process_once_the_next_one_runs() {
    let fixture = Fixture::new(&leaves_jobs(), &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    let jobs = fixture.jobs();
    let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");
    kill_process(daemon, Signal::KILL).expect("the signal is sent");
    assert_all_gone(&[daemon]);

    let run = fixture.command(&["run", "--interactive"]);
    let terminal = Terminal::spawn(run, &TerminalOptions::default());

    assert_all_gone(&jobs);
    fixture.wait_for_end(TaskState::Error);
    drop(terminal);
}

#[test]
fn an_agent_that_fails_ends_the_task_with_an_error() {
    let fixture = Fixture::new("exit 3\n", &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);

    fixture.start();

    let reason = fixture.wait_for_end(TaskState::Error);
    assert_eq!(reason, "the agent exited with code 3");
}

#[test]
fn a_session_whose_agent_never_starts_ends_for_the_client() {
    let config = format!("{INTERACTIVE}{PASSING}[worktree]\nsetup = \"sleep 1; exit 7\"\n");
    let fixture = Fixture::new("", &config);
    let _stop = StopDaemon(&fixture.home);

    let mut terminal = fixture.terminal(&["run", "--interactive"]);

    terminal.wait_for_exit(LONG);
    fixture.wait_for_end(TaskState::Error);
    assert_eq!(terminal.modes(), Modes::PLAIN);
    terminal.wait_for_text(LONG, "session has ended");
}

#[test]
fn an_agent_without_interactive_args_is_refused_before_a_task_is_created() {
    let fixture = Fixture::new("", PASSING);
    let _stop = StopDaemon(&fixture.home);

    let mut terminal = fixture.terminal(&["run", "--interactive", "fix it"]);

    assert_eq!(terminal.wait_for_exit(LONG).code(), Some(1));
    let text = terminal.screen_text().replace('\n', "");
    assert!(text.contains("add `interactive_args`"), "{text}");
    assert!(text.contains("nook.toml"), "{text}");
    assert_eq!(fixture.store().tasks().expect("they are read"), []);
}

#[test]
fn a_prompt_that_the_agent_would_not_get_is_refused() {
    let config = format!("interactive_args = [\"chat\"]\n{PASSING}");
    let fixture = Fixture::new("", &config);
    let _stop = StopDaemon(&fixture.home);

    let mut terminal = fixture.terminal(&["run", "--interactive", "fix it"]);

    assert_eq!(terminal.wait_for_exit(LONG).code(), Some(1));
    terminal.wait_for_text(LONG, "does not get a prompt");
    assert_eq!(fixture.store().tasks().expect("they are read"), []);
}

#[test]
fn without_a_terminal_nothing_is_started() {
    let fixture = Fixture::new("", &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.command(&["run", "--interactive"]).output();

    let output = output.expect("nook should run");
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr_of(&output).contains("needs a terminal"));
    assert!(pid_in_lock(&fixture.home).is_none());
}

#[test]
fn an_agent_that_is_not_interactive_has_no_terminal_and_no_input() {
    let script = "if test -t 0 || test -t 1 || test -t 2; then exit 4; fi\n\
                  if (: < /dev/tty) 2> /dev/null; then exit 5; fi\n\
                  test -z \"$(cat)\"\n\
                  touch added\n";
    let config = format!("args = [\"{{prompt}}\"]\n{INTERACTIVE}{PASSING}");
    let fixture = Fixture::new(script, &config);
    let _stop = StopDaemon(&fixture.home);

    // From a terminal, which the agent must not get.
    let mut terminal = fixture.terminal(&["run", "fix it", "--wait"]);
    let status = terminal.wait_for_exit(LONG);
    assert!(status.success(), "{}", terminal.screen_text());

    let mut attach = fixture.terminal(&["task", "attach", "1"]);
    assert_eq!(attach.wait_for_exit(LONG).code(), Some(1));
    attach.wait_for_text(LONG, "task 1 is not interactive");
}

#[test]
fn a_session_that_has_ended_cannot_be_attached_to() {
    let fixture = Fixture::new("touch added\n", &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    fixture.wait_for_end(TaskState::Passed);

    let mut attach = fixture.terminal(&["task", "attach", "1"]);

    assert_eq!(attach.wait_for_exit(LONG).code(), Some(1));
    attach.wait_for_text(LONG, "its session has ended");
}

#[test]
fn a_client_does_not_wait_for_the_checks_of_a_recheck() {
    let gate = format!(
        "[[gate]]\nname = \"test\"\ncommand = '''r=../../../../records; \
         if test -e $r/hold; then touch $r/held; {}; fi; test -e $r/held'''\n",
        wait_while_exists("$r/hold")
    );
    let fixture = Fixture::new("touch added\n", &format!("{INTERACTIVE}{gate}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    fixture.wait_for_end(TaskState::Failed);
    fs::write(fixture.record("hold"), "").expect("the file is written");
    let recheck = fixture
        .command(&["task", "recheck", "1"])
        .output()
        .expect("nook should run");
    assert!(recheck.status.success(), "{recheck:?}");
    wait_until(LONG, || {
        fixture.record("held").exists().then_some(()).ok_or("")
    });

    let mut attach = fixture.terminal(&["task", "attach", "1"]);

    assert!(attach.wait_for_exit(LONG).success());
    attach.wait_for_text(LONG, "the session has ended; task 1 is verifying");
    fs::remove_file(fixture.record("hold")).expect("the file is removed");
    // The result changed although the commit did not.
    fixture.wait_for_end(TaskState::NeedsReview);
}

#[test]
fn a_retry_of_an_interactive_task_opens_another_session() {
    // The first run changes nothing that the check accepts.
    let script = format!(
        "if [ ! -e \"$records/again\" ]; then touch \"$records/again\" other; exit; fi\n\
         echo \"$@\" > \"$records/args\"\n{READS_A_LINE}"
    );
    let plain = "[[agent]]\nname = \"plain\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n";
    let fixture = Fixture::new(&script, &format!("{INTERACTIVE}{plain}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    fixture.start();
    fixture.wait_for_end(TaskState::Failed);
    let retry = |options: &[&str]| {
        let args = [&["task", "retry", "1"], options].concat();
        fixture.command(&args).output().expect("nook should run")
    };
    let refused = retry(&["--agent", "plain"]);
    assert_eq!(refused.status.code(), Some(1));
    let message = stderr_of(&refused);
    assert!(message.contains("cannot run interactively"), "{message}");

    assert!(retry(&[]).status.success());

    let mut session = fixture.terminal(&["task", "attach", "1"]);
    session.wait_for_text(LONG, "say something: ");
    session.send(b"hello\r");
    assert!(session.wait_for_exit(LONG).success());
    fixture.wait_for_end(TaskState::Passed);
    let args = fs::read_to_string(fixture.record("args")).expect("it was written");
    assert_eq!(args, "chat\n");
}

#[test]
fn a_task_that_goes_back_because_its_agent_cannot_start_says_why_and_keeps_the_text() {
    let script = "echo \"$@\" >> \"$records/args\"\n";
    let fixture = Fixture::new(script, &format!("{INTERACTIVE}{PASSING}"));
    let _stop = StopDaemon(&fixture.home);
    let nook = |args: &[&str]| {
        let output = fixture.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{output:?}");
    };
    fixture.start();
    let failed = fixture.wait_for_end(TaskState::Failed);
    let program = fixture.home.path().join("agent.sh");
    let away = fixture.home.path().join("away.sh");
    fs::rename(&program, &away).expect("it is there");

    nook(&["task", "retry", "1", "--prompt", "Keep the old name."]);
    let reason = fixture.wait_for_end(TaskState::Failed);
    let says = format!("{failed}; in the last run, its agent did not start: ");
    assert!(reason.starts_with(&says), "{reason}");
    assert!(reason.contains("agent.sh"), "{reason}");

    fs::rename(&away, &program).expect("it is there");
    nook(&["task", "retry", "1"]);
    fixture.wait_until_finished();
    let args = fs::read_to_string(fixture.record("args")).expect("it was written");
    let last = args.split("chat\n").nth(1).expect("the agent ran twice");
    assert!(last.contains("Keep the old name."), "{args}");
}

/// A project whose agent adds a file in the first run of a task, and runs `again` in each
/// later one. It exits without a message. Nook copies `.env`, which is not ignored, into
/// the worktree. `worktree` continues the `[worktree]` section.
fn exits_without_a_message(again: &str, worktree: &str) -> Fixture {
    let script = format!(
        "if [ -e \"$records/again\" ]; then {again}; exit; fi\n\
         touch \"$records/again\"\n\
         echo x > added\n"
    );
    let config = format!("{INTERACTIVE}{PASSING}[worktree]\ncopy = [\".env\"]\n{worktree}");
    let fixture = Fixture::new(&script, &config);
    fixture.repo.write(".env", "TOKEN=1\n");
    fixture
}

/// Runs the task of `fixture`, drops it, retries it, and waits until the retry has ended.
/// Returns the task from after the drop and from after the retry.
fn drop_and_retry(fixture: &Fixture) -> (Task, Task) {
    let nook = |args: &[&str]| {
        let output = fixture.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{output:?}");
    };
    fixture.start();
    fixture.wait_for_end(TaskState::Passed);
    nook(&["task", "drop", "1", "--note", "not now"]);
    let dropped = fixture.task();
    assert!(!fixture.worktree().exists());
    nook(&["task", "retry", "1"]);
    let retried = fixture.wait_until_finished();
    assert_eq!(retried.runs, 2);
    (dropped, retried)
}

#[test]
fn a_retry_that_goes_back_to_dropped_leaves_no_worktree_and_keeps_the_branch() {
    // Shows that the retry had a worktree.
    let fixture = exits_without_a_message("cp added \"$records/found\"", "");
    let _stop = StopDaemon(&fixture.home);

    let (dropped, retried) = drop_and_retry(&fixture);

    assert!(fixture.record("found").exists());
    assert_eq!(retried.state, TaskState::Dropped, "{}", retried.reason);
    assert_eq!(retried.reason, dropped.reason);
    assert!(!fixture.worktree().exists());
    let listed = fixture.repo.git(&["worktree", "list"]);
    assert!(!listed.contains("nook-1"), "{listed}");
    assert_eq!(fixture.repo.git(&["show", "nook/1:added"]), "x");
    let events = fixture.store().events(id()).expect("they are read");
    let changed = events
        .iter()
        .find(|recorded| matches!(recorded.event, Event::RefsChanged(_)));
    assert!(changed.is_none(), "{changed:?}");
}

#[test]
fn a_conversation_does_not_begin_if_nook_cannot_keep_the_files_from_before() {
    let fixture = Fixture::new(
        "touch \"$records/began\"\n",
        &format!("{INTERACTIVE}{PASSING}"),
    );
    let _stop = StopDaemon(&fixture.home);
    let index = fixture.home.nook_dir().join("projects/app/changes-1");
    fs::create_dir_all(index.join("in-the-way")).expect("it should be created");

    fixture.start();

    let reason = fixture.wait_for_end(TaskState::Error);
    assert!(reason.contains("changes-1"), "{reason}");
    assert!(!fixture.record("began").exists());
}

#[test]
fn a_retry_does_not_go_back_if_nobody_knows_whether_something_changed() {
    let fixture = exits_without_a_message("true", "");
    // Nook does not look into a repository inside of the worktree.
    let nested = TestRepo::init(fixture.repo.path().join("nested"));
    nested.set_user();
    nested.write("file", "one\n").commit("nested");
    fixture.repo.commit("add a submodule");
    let _stop = StopDaemon(&fixture.home);

    let (_, retried) = drop_and_retry(&fixture);

    assert_eq!(retried.state, TaskState::Passed, "{}", retried.reason);
    assert!(fixture.worktree().exists());
}

#[test]
fn what_the_setup_of_such_a_retry_changed_is_in_a_commit_on_the_branch() {
    // The branch has `added` when the setup of the retry runs.
    let setup = "setup = \"echo run >> ../../../../setups; cp ../../../../setups added; \
                 touch made\"\n";
    let fixture = exits_without_a_message("true", setup);
    let _stop = StopDaemon(&fixture.home);

    let (dropped, retried) = drop_and_retry(&fixture);

    assert_eq!(retried.state, TaskState::Dropped, "{}", retried.reason);
    assert!(!fixture.worktree().exists());
    assert_eq!(fixture.repo.git(&["show", "nook/1:added"]), "run\nrun");
    assert_eq!(fixture.repo.git(&["ls-tree", "nook/1", "made"]), "");
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    let saved = format!("(uncommitted changes are in commit {})", &head[..12]);
    assert_eq!(retried.reason, format!("{} {saved}", dropped.reason));
}

#[test]
fn such_a_retry_is_an_error_if_its_worktree_cannot_be_removed() {
    let fixture = exits_without_a_message("echo TOKEN=2 > .env", "");
    let _stop = StopDaemon(&fixture.home);

    let (_, retried) = drop_and_retry(&fixture);

    // As when the user drops a task with such a file. Another drop is possible.
    assert_eq!(retried.state, TaskState::Error, "{}", retried.reason);
    assert!(retried.reason.contains(".env"), "{}", retried.reason);
    let copy = fs::read_to_string(fixture.worktree().join(".env")).expect("it is there");
    assert_eq!(copy, "TOKEN=2\n");
}
