//! Tests that a command starts the daemon it needs, and what it does when a
//! daemon of another protocol version is running.

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nook_core::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_test_support::TempHome;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

const LONG: Duration = Duration::from_secs(30);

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

/// `nook daemon start` on `home`, with its output captured.
fn nook_start(home: &TempHome) -> Command {
    let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
    command
        .args(["daemon", "start"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The pid that the lock file holds, if it holds one.
fn pid_in_lock(home: &TempHome) -> Option<Pid> {
    let content = std::fs::read_to_string(lock_of(home)).ok()?;
    Pid::from_raw(content.trim().parse().ok()?)
}

fn is_alive(pid: Pid) -> bool {
    test_kill_process(pid).is_ok()
}

/// Stops the daemon that a command started when the guard is dropped, so a
/// failing test leaves none behind. The daemon is not the test's child, so
/// the test finds it by the pid in its lock file.
struct StopDaemon<'a>(&'a TempHome);

impl Drop for StopDaemon<'_> {
    fn drop(&mut self) {
        let Some(pid) = pid_in_lock(self.0) else {
            return;
        };
        let deadline = Instant::now() + LONG;
        // An error means the daemon is already gone.
        let _ = kill_process(pid, Signal::TERM);
        while is_alive(pid) {
            if Instant::now() >= deadline {
                let _ = kill_process(pid, Signal::KILL);
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// A connection to a daemon.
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

fn assert_lock_is_held(home: &TempHome) {
    let file = File::open(lock_of(home)).expect("the lock file should exist");
    assert!(
        matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
        "the lock should be held"
    );
}

fn daemons_started(home: &TempHome) -> usize {
    std::fs::read_to_string(log_of(home)).map_or(0, |log| log.matches("daemon started").count())
}

/// Exactly one daemon runs: the lock file names a live process, which holds
/// the lock, and the log shows that no other daemon ever started.
fn assert_exactly_one_daemon(home: &TempHome) {
    let pid = pid_in_lock(home).expect("the lock file should hold a pid");
    assert!(is_alive(pid), "the daemon {pid:?} should be alive");
    assert_lock_is_held(home);
    assert_eq!(daemons_started(home), 1, "{}", log_of(home).display());
}

/// A daemon of another protocol version, run by the test: it holds the lock,
/// listens on the socket, and answers every handshake with a version mismatch.
///
/// With no active task it answers one connection, then removes the socket and
/// releases the lock, as an idle daemon does. With active tasks it keeps
/// serving until the value is dropped.
struct StandInDaemon {
    socket: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StandInDaemon {
    fn start(home: &TempHome, active_tasks: u32) -> Self {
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
                    answer_with_a_mismatch(stream.expect("a client should connect"), active_tasks);
                    if active_tasks == 0 {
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

/// Answers each line of `stream` with a version mismatch of the given state
/// until the client closes the connection.
fn answer_with_a_mismatch(stream: UnixStream, active_tasks: u32) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
        line.clear();
        let response = Response::error(
            ErrorCode::VersionMismatch {
                daemon_protocol: PROTOCOL_VERSION + 1,
                client_protocol: PROTOCOL_VERSION,
                active_tasks,
            },
            "the stand-in speaks another protocol",
        );
        let mut out = serde_json::to_vec(&response).expect("a response serializes");
        out.push(b'\n');
        if reader.get_mut().write_all(&out).is_err() || response.stops_the_daemon() {
            return;
        }
    }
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
fn an_idle_daemon_of_another_protocol_is_replaced() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let _old = StandInDaemon::start(&home, 0);

    let output = nook_start(&home).output().expect("nook should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_exactly_one_daemon(&home);
    assert_handshake_welcomes(&home);
}

#[test]
fn a_busy_daemon_of_another_protocol_is_left_running() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let _old = StandInDaemon::start(&home, 1);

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
