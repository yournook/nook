//! What a command does when no daemon runs, or one of another protocol version.

mod common;

use std::fs::{DirBuilder, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use common::{LONG, StopDaemon, assert_lock_is_held, is_alive, pid_in_lock, running_daemon};
use nook_core::service::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_test_support::{TempHome, stderr_of, wait_until, write_executable};
use rustix::process::{Pid, Signal, getsid, kill_process};

fn nook_dir_of(home: &TempHome) -> PathBuf {
    home.nook_dir()
}

fn socket_of(home: &TempHome) -> PathBuf {
    nook_dir_of(home).join("daemon.sock")
}

fn lock_of(home: &TempHome) -> PathBuf {
    nook_dir_of(home).join("daemon.lock")
}

fn log_of(home: &TempHome) -> PathBuf {
    nook_dir_of(home).join("daemon.log")
}

fn create_private_nook_dir(home: &TempHome) {
    DirBuilder::new()
        .mode(0o700)
        .create(nook_dir_of(home))
        .expect("the data directory should be created");
}

fn nook_start(home: &TempHome) -> Command {
    let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
    command
        .args(["daemon", "start"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

struct Client(BufReader<UnixStream>);

impl Client {
    fn connect(home: &TempHome) -> Self {
        let stream = UnixStream::connect(socket_of(home)).expect("the socket should accept");
        stream
            .set_read_timeout(Some(LONG))
            .expect("the read timeout should be set");
        Self(BufReader::new(stream))
    }

    fn hello(&mut self) -> Response {
        let mut line = serde_json::to_vec(&Request::Hello {
            protocol: PROTOCOL_VERSION,
        })
        .expect("a request serializes");
        line.push(b'\n');
        self.0
            .get_mut()
            .write_all(&line)
            .expect("the hello should be sent");
        let mut answer = String::new();
        self.0
            .read_line(&mut answer)
            .expect("an answer should arrive");
        serde_json::from_str(&answer).unwrap_or_else(|error| panic!("{error}: {answer:?}"))
    }
}

fn assert_handshake_welcomes(home: &TempHome) {
    let response = Client::connect(home).hello();
    assert!(
        matches!(&response, Response::Welcome { protocol, .. } if *protocol == PROTOCOL_VERSION),
        "{response:?}"
    );
}

fn daemons_started(home: &TempHome) -> usize {
    std::fs::read_to_string(log_of(home)).map_or(0, |log| log.matches("daemon started").count())
}

/// The lock file names a live process, which holds the lock, and the log shows that no other daemon
/// ever started.
fn assert_exactly_one_daemon(home: &TempHome) {
    let pid = pid_in_lock(home).expect("the lock file should hold a pid");
    assert!(is_alive(pid), "the daemon {pid:?} should be alive");
    assert_lock_is_held(home);
    assert_eq!(daemons_started(home), 1, "{}", log_of(home).display());
}

/// It holds the lock, listens on the socket, and answers every handshake with a version mismatch.
///
/// If it is older than the client and has no active task, it answers one connection, then removes
/// the socket and releases the lock, as a daemon does. Otherwise it serves until the value is
/// dropped.
struct StandInDaemon {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StandInDaemon {
    fn start(home: &TempHome, protocol: u32, active_tasks: u32) -> Self {
        create_private_nook_dir(home);
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(lock_of(home))
            .expect("the lock file should open");
        lock.try_lock().expect("the lock should be free");
        let socket = socket_of(home);
        let listener = UnixListener::bind(&socket).expect("the socket should bind");
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let stop = Arc::clone(&stop);
            let socket = socket.clone();
            move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let stream = stream.expect("a client should connect");
                    if answer_with_a_mismatch(stream, protocol, active_tasks) {
                        break;
                    }
                }
                let _ = std::fs::remove_file(&socket);
                drop(listener);
                drop(lock);
            }
        });
        Self {
            socket,
            stop,
            thread: Some(thread),
        }
    }
}

/// Returns whether the daemon stops.
fn answer_with_a_mismatch(stream: UnixStream, protocol: u32, active_tasks: u32) -> bool {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
        line.clear();
        let response = Response::error(
            ErrorCode::VersionMismatch {
                daemon_protocol: protocol,
                client_protocol: PROTOCOL_VERSION,
                active_tasks,
            },
            "the stand-in speaks another protocol",
        );
        let mut out = serde_json::to_vec(&response).expect("a response serializes");
        out.push(b'\n');
        if response.stops_the_daemon() {
            let _ = reader.get_mut().write_all(&out);
            return true;
        }
        if reader.get_mut().write_all(&out).is_err() {
            break;
        }
    }
    false
}

impl Drop for StandInDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread if it still waits in `accept`. The connection
        // fails when the thread has already left.
        let _ = UnixStream::connect(&self.socket);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[test]
fn a_command_with_no_daemon_starts_exactly_one() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);

    let output = nook_start(&home).output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_exactly_one_daemon(&home);
    assert_handshake_welcomes(&home);
}

/// An agent that runs `nook` has the `TMPDIR` of its task, which goes with the task.
#[test]
fn a_daemon_does_not_keep_the_directory_for_temporary_files_of_who_started_it() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let temporary = home.path().join("of-a-task");

    let started = nook_start(&home).env("TMPDIR", &temporary).output();

    let started = started.expect("nook should run");
    assert!(started.status.success(), "{}", stderr_of(&started));
    let pid = pid_in_lock(&home).expect("the lock file should hold a pid");
    let mut ps = home.command("ps");
    ps.args(["eww", "-p", &pid.as_raw_nonzero().to_string()]);
    let shown = ps.output().expect("ps should run").stdout;
    let shown = String::from_utf8_lossy(&shown);
    let of_the_home = format!("HOME={}", home.path().display());
    // What is shown can have secrets of whoever runs the tests.
    assert!(shown.contains(&of_the_home), "ps shows the environment");
    assert!(!shown.contains("TMPDIR="));
}

#[test]
fn a_socket_file_with_no_listener_is_replaced() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    create_private_nook_dir(&home);
    drop(UnixListener::bind(socket_of(&home)).expect("the socket should bind"));
    assert!(socket_of(&home).exists(), "the socket file should stay");

    let output = nook_start(&home).output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_exactly_one_daemon(&home);
    assert_handshake_welcomes(&home);
}

/// Without the cause, a person would only read that no daemon answers, after many attempts.
#[test]
fn a_daemon_that_cannot_start_says_why() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    create_private_nook_dir(&home);
    let projects = nook_dir_of(&home).join("projects.toml");
    std::fs::create_dir(&projects).expect("it should be created");

    let output = nook_start(&home).output().expect("nook should run");

    let says = stderr_of(&output);
    assert!(!output.status.success(), "{says}");
    assert!(
        says.contains("could not start the daemon (exit status"),
        "{says}"
    );
    assert!(says.contains(&projects.display().to_string()), "{says}");
}

#[test]
fn two_commands_at_once_start_exactly_one_daemon() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);

    let first = nook_start(&home).spawn().expect("nook should run");
    let second = nook_start(&home).spawn().expect("nook should run");
    let first = first.wait_with_output().expect("nook should finish");
    let second = second.wait_with_output().expect("nook should finish");

    assert!(first.status.success(), "{}", stderr_of(&first));
    assert!(second.status.success(), "{}", stderr_of(&second));
    assert_exactly_one_daemon(&home);
    assert_handshake_welcomes(&home);
}

#[test]
fn an_idle_daemon_of_an_older_protocol_is_replaced() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let _old = StandInDaemon::start(&home, PROTOCOL_VERSION - 1, 0);

    let output = nook_start(&home).output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_exactly_one_daemon(&home);
    assert_handshake_welcomes(&home);
}

#[test]
fn a_busy_daemon_of_an_older_protocol_is_left_running() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let _old = StandInDaemon::start(&home, PROTOCOL_VERSION - 1, 1);

    let output = nook_start(&home).output().expect("nook should run");

    let stderr = stderr_of(&output);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("nook daemon stop"), "{stderr}");
    let response = Client::connect(&home).hello();
    assert!(
        matches!(
            &response,
            Response::Error {
                code: ErrorCode::VersionMismatch {
                    active_tasks: 1,
                    ..
                },
                ..
            }
        ),
        "the stand-in should still answer: {response:?}"
    );
    assert_lock_is_held(&home);
    assert_eq!(daemons_started(&home), 0, "no daemon should have started");
}

#[test]
fn a_daemon_of_a_newer_protocol_is_left_running_and_the_command_says_what_to_do() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let _new = StandInDaemon::start(&home, PROTOCOL_VERSION + 1, 0);

    let output = nook_start(&home).output().expect("nook should run");

    let stderr = stderr_of(&output);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("the daemon of a newer nook"), "{stderr}");
    assert!(stderr.contains("`nook daemon stop`"), "{stderr}");
    assert_lock_is_held(&home);
    assert_eq!(daemons_started(&home), 0, "no daemon should have started");
}

/// As if another command had stopped it, or a client of a newer version.
#[test]
fn a_daemon_that_is_stopped_before_it_answers_is_started_again() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let shell = home.path().join("shell");
    let script = "#!/bin/sh\nmkdir \"$0.used\" 2>/dev/null && kill -TERM $PPID\n\
                  exec /bin/sh \"$@\"\n";
    write_executable(&shell, script);

    let output = nook_start(&home).env("SHELL", &shell).output();

    let output = output.expect("nook should run");
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(daemons_started(&home), 2);
    assert_handshake_welcomes(&home);
}

/// Only macOS tells the client before it sends its request. Elsewhere the request
/// fails, as in `a_command_that_loses_the_daemon_says_what_to_do`.
#[cfg(target_os = "macos")]
#[test]
fn a_daemon_that_closes_right_after_its_welcome_is_started_again() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    create_private_nook_dir(&home);
    let socket = socket_of(&home);
    let listener = UnixListener::bind(&socket).expect("the socket should bind");
    let daemon = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a client should connect");
        let mut reader = BufReader::new(stream);
        reader.read_line(&mut String::new()).expect("a hello");
        std::fs::remove_file(&socket).expect("the socket should be removed");
        let welcome = Response::Welcome {
            protocol: PROTOCOL_VERSION,
            version: "test".to_owned(),
        };
        // Without the end of the line, the client has the welcome only once the
        // connection is closed.
        let welcome = serde_json::to_vec(&welcome).expect("a response serializes");
        reader
            .get_mut()
            .write_all(&welcome)
            .expect("a client reads");
    });

    let output = nook_start(&home).output().expect("nook should run");

    daemon.join().expect("the client should say hello");
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_exactly_one_daemon(&home);
    assert_handshake_welcomes(&home);
}

#[test]
fn a_command_that_loses_the_daemon_says_what_to_do() {
    let home = TempHome::new();
    create_private_nook_dir(&home);
    let listener = UnixListener::bind(socket_of(&home)).expect("the socket should bind");
    let daemon = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("a client should connect");
        let mut reader = BufReader::new(stream);
        reader.read_line(&mut String::new()).expect("a hello");
        let welcome = Response::Welcome {
            protocol: PROTOCOL_VERSION,
            version: "test".to_owned(),
        };
        let mut line = serde_json::to_vec(&welcome).expect("a response serializes");
        line.push(b'\n');
        reader.get_mut().write_all(&line).expect("a client reads");
        reader.read_line(&mut String::new()).expect("a request");
    });

    let output = nook_start(&home).output().expect("nook should run");

    daemon.join().expect("the client should send a request");
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(
        stderr
            .contains("the daemon stopped before it answered; check what was done, and try again"),
        "{stderr}"
    );
}

/// A process without a terminal of its own cannot read from the user's.
#[test]
fn a_daemon_started_by_a_command_leads_a_session_of_its_own() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);

    let output = nook_start(&home).output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    let pid = pid_in_lock(&home).expect("the lock file should hold a pid");
    assert_eq!(getsid(Some(pid)).unwrap(), pid);
}

/// How long a daemon may outlive the test process that started it.
const OUTLIVES_TEST: Duration = Duration::from_secs(10);

/// The test process that gets killed. It prints the pid of its daemon and its own home, and waits
/// until its standard input ends.
#[test]
#[ignore = "runs only as the process that `a_daemon_stops_when_the_test_that_started_it_is_killed` kills"]
fn killed_test_fixture() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);

    let output = nook_start(&home).output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    let pid = pid_in_lock(&home).expect("the lock file should hold a pid");
    println!(
        "\ndaemon {} {}",
        pid.as_raw_nonzero(),
        home.path().display()
    );
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Also kills the daemon if it is still there, and removes the home that a killed fixture leaves
/// behind.
struct KilledTest {
    fixture: Child,
    home: Option<PathBuf>,
}

impl KilledTest {
    fn kill_fixture(&mut self) {
        // Errors mean the process is already gone. A process that nobody has
        // waited for still has its pid, so the daemon would take it for alive.
        let _ = self.fixture.kill();
        let _ = self.fixture.wait();
    }
}

impl Drop for KilledTest {
    fn drop(&mut self) {
        self.kill_fixture();
        if let Some(home) = &self.home {
            if let Some(daemon) = running_daemon(&home.join(".nook")) {
                let _ = kill_process(daemon, Signal::KILL);
            }
            let _ = std::fs::remove_dir_all(home);
        }
    }
}

#[test]
fn a_daemon_stops_when_the_test_that_started_it_is_killed() {
    let mut fixture = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args([
            "autostart::killed_test_fixture",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the fixture should start");
    let stdout = fixture.stdout.take().expect("stdout is piped");
    let mut test = KilledTest {
        fixture,
        home: None,
    };
    // Ends without the line if the fixture fails, because `nook daemon start`
    // gives up on its own.
    let (daemon, home) = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .find_map(|line| {
            let (pid, home) = line.strip_prefix("daemon ")?.split_once(' ')?;
            Some((Pid::from_raw(pid.parse().ok()?)?, PathBuf::from(home)))
        })
        .expect("the fixture should print its daemon");
    test.home = Some(home);
    assert!(is_alive(daemon), "the daemon should run");

    test.kill_fixture();

    wait_until(OUTLIVES_TEST, || {
        if is_alive(daemon) {
            Err("the daemon still runs")
        } else {
            Ok(())
        }
    });
}
