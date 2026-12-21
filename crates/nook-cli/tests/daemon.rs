//! Tests of `nook daemon run`: the single-instance lock, shutdown, and the
//! socket protocol.

use std::fs::{DirBuilder, File, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use nook_core::protocol::{ErrorCode, MAX_LINE_BYTES, PROTOCOL_VERSION, Request, Response};
use nook_test_support::{TempHome, wait_until};
use rustix::process::{Pid, Signal, kill_process};

const LONG: Duration = Duration::from_secs(30);

/// A `nook daemon run` process that is killed when the guard is dropped, so a
/// failing test leaves no daemon behind.
struct Daemon(Child);

impl Daemon {
    /// Starts a daemon on `home` and waits until it holds the lock.
    fn start(home: &TempHome) -> Self {
        let mut daemon = Self(
            home.command(env!("CARGO_BIN_EXE_nook"))
                .args(["daemon", "run"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("nook should start"),
        );
        daemon.wait_until_ready(&lock_path(home));
        daemon
    }

    /// The daemon writes its process ID to the lock file once it holds the
    /// lock. The test does not probe the lock with `try_lock` to learn that,
    /// because a probe that succeeds would take the lock from the daemon.
    fn wait_until_ready(&mut self, lock: &Path) {
        let pid = self.0.id().to_string();
        wait_until(LONG, || {
            if let Some(status) = self.0.try_wait().expect("the daemon should be waited for") {
                return Err(format!("the daemon exited early with {status}"));
            }
            match std::fs::read_to_string(lock) {
                Ok(content) if content.trim() == pid => Ok(()),
                other => Err(format!("the lock file holds {other:?}")),
            }
        });
    }

    /// Connects to the daemon's socket, waiting until it accepts, and returns
    /// the connection before any handshake.
    fn connect(&mut self, home: &TempHome) -> Client {
        let socket = socket_path(home);
        wait_until(LONG, || {
            if let Some(status) = self.0.try_wait().expect("the daemon should be waited for") {
                return Err(format!("the daemon exited early with {status}"));
            }
            UnixStream::connect(&socket).map_err(|error| format!("cannot connect: {error}"))
        })
        .into()
    }

    /// Connects and completes the handshake.
    fn connect_and_shake_hands(&mut self, home: &TempHome) -> Client {
        let mut client = self.connect(home);
        client.shake_hands();
        client
    }

    fn terminate(&self) {
        let pid = Pid::from_raw(self.0.id().cast_signed()).expect("the pid is valid");
        kill_process(pid, Signal::TERM).expect("SIGTERM should be sent");
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // Errors mean the daemon is already gone.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lock_path(home: &TempHome) -> std::path::PathBuf {
    home.nook_dir().join("daemon.lock")
}

fn socket_path(home: &TempHome) -> PathBuf {
    home.nook_dir().join("daemon.sock")
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("the path should exist")
        .permissions()
        .mode()
        & 0o777
}

/// A connection to the daemon. Reads time out, so a daemon that does not
/// answer fails the test instead of hanging it.
struct Client(BufReader<UnixStream>);

impl From<UnixStream> for Client {
    fn from(stream: UnixStream) -> Self {
        stream
            .set_read_timeout(Some(LONG))
            .expect("the read timeout should be set");
        Self(BufReader::new(stream))
    }
}

impl Client {
    /// Sends `line` and a newline.
    fn send(&mut self, line: &[u8]) {
        let stream = self.0.get_mut();
        stream.write_all(line).expect("the line should be sent");
        stream.write_all(b"\n").expect("the newline should be sent");
    }

    fn receive(&mut self) -> Response {
        let mut line = String::new();
        self.0
            .read_line(&mut line)
            .expect("a response should arrive");
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line:?}"))
    }

    fn request(&mut self, request: &Request) -> Response {
        self.send(&serde_json::to_vec(request).expect("a request serializes"));
        self.receive()
    }

    fn hello(&mut self, protocol: u32) -> Response {
        self.request(&Request::Hello { protocol })
    }

    fn shake_hands(&mut self) {
        assert!(
            matches!(self.hello(PROTOCOL_VERSION), Response::Welcome { .. }),
            "the handshake should succeed"
        );
    }
}

fn error_code(response: Response) -> ErrorCode {
    match response {
        Response::Error { code, .. } => code,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn assert_lock_is_held(home: &TempHome) {
    let file = File::open(lock_path(home)).expect("the lock file should exist");
    assert!(
        matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
        "the lock should be held"
    );
}

#[test]
fn a_second_daemon_exits_and_the_first_keeps_the_lock() {
    let home = TempHome::new();
    let mut first = Daemon::start(&home);

    let second = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["daemon", "run"])
        .output()
        .expect("nook should run");

    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(!second.status.success(), "{stderr}");
    assert!(stderr.contains("already running"), "{stderr}");
    assert!(
        first.0.try_wait().unwrap().is_none(),
        "the first daemon should still run"
    );
    assert_lock_is_held(&home);
}

/// Otherwise a test would leave its daemon behind without a word.
#[test]
fn a_daemon_refuses_to_watch_something_that_is_not_a_pid() {
    let home = TempHome::new();

    let output = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["daemon", "run"])
        .env("NOOK_STOP_WITH_PID", "test")
        .output()
        .expect("nook should run");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("NOOK_STOP_WITH_PID"), "{stderr}");
}

#[test]
fn a_killed_daemon_leaves_no_stale_lock() {
    let home = TempHome::new();
    let mut first = Daemon::start(&home);
    first.0.kill().expect("SIGKILL should be sent");
    first.0.wait().expect("the daemon should be reaped");

    let mut second = Daemon::start(&home);

    assert!(
        second.0.try_wait().unwrap().is_none(),
        "the new daemon should still run"
    );
    assert_lock_is_held(&home);
    second.terminate();
    let status = wait_until(LONG, || second.0.try_wait().unwrap().ok_or("still running"));
    assert!(status.success(), "{status}");
}

#[test]
fn the_socket_is_private_and_so_is_its_directory() {
    let home = TempHome::new();
    let mut daemon = Daemon::start(&home);

    // A completed handshake means the daemon is serving, which happens after
    // it has set the modes.
    daemon.connect_and_shake_hands(&home);

    assert_eq!(mode_of(&socket_path(&home)), 0o600);
    assert_eq!(mode_of(&home.nook_dir()), 0o700);
}

#[test]
fn an_existing_data_directory_is_made_private() {
    let home = TempHome::new();
    DirBuilder::new()
        .mode(0o755)
        .create(home.nook_dir())
        .expect("the data directory should be created");
    std::fs::set_permissions(home.nook_dir(), std::fs::Permissions::from_mode(0o755))
        .expect("the mode should be set regardless of the umask");
    let mut daemon = Daemon::start(&home);

    daemon.connect_and_shake_hands(&home);

    assert_eq!(mode_of(&home.nook_dir()), 0o700);
}

#[test]
fn each_bad_line_gets_its_error_code_and_a_new_connection_still_shakes_hands() {
    let home = TempHome::new();
    let mut daemon = Daemon::start(&home);
    let mut client = daemon.connect(&home);

    client.send(b"this is not json");
    assert_eq!(error_code(client.receive()), ErrorCode::InvalidJson);

    client.send(br#"{"type":"nope"}"#);
    assert_eq!(error_code(client.receive()), ErrorCode::UnknownCommand);

    client.send(br#"{"type":"ping"}"#);
    assert_eq!(error_code(client.receive()), ErrorCode::HandshakeRequired);

    // The connection survives the errors above, and the daemon reads past the
    // long line without keeping it.
    client.send(&vec![b'a'; MAX_LINE_BYTES + 1]);
    assert_eq!(error_code(client.receive()), ErrorCode::LineTooLong);

    let mut fresh = daemon.connect(&home);
    fresh.shake_hands();
    assert_eq!(fresh.request(&Request::Ping), Response::Pong);
}

#[test]
fn an_idle_daemon_goes_on_after_a_client_of_an_older_protocol_version() {
    let home = TempHome::new();
    let mut daemon = Daemon::start(&home);
    let mut old = daemon.connect(&home);

    let response = old.hello(PROTOCOL_VERSION - 1);

    assert_eq!(
        error_code(response),
        ErrorCode::VersionMismatch {
            daemon_protocol: PROTOCOL_VERSION,
            client_protocol: PROTOCOL_VERSION - 1,
            active_tasks: 0,
        }
    );
    // The connection of a daemon that stops would end.
    old.shake_hands();
    assert_eq!(old.request(&Request::Ping), Response::Pong);
}

#[test]
fn an_idle_daemon_reports_both_versions_to_a_newer_protocol_version_and_stops() {
    let home = TempHome::new();
    let mut daemon = Daemon::start(&home);
    let mut client = daemon.connect(&home);

    let response = client.hello(PROTOCOL_VERSION + 1);

    assert_eq!(
        error_code(response),
        ErrorCode::VersionMismatch {
            daemon_protocol: PROTOCOL_VERSION,
            client_protocol: PROTOCOL_VERSION + 1,
            active_tasks: 0,
        }
    );
    let status = wait_until(LONG, || daemon.0.try_wait().unwrap().ok_or("still running"));
    assert!(status.success(), "{status}");
    assert!(!socket_path(&home).exists());
}

#[test]
fn sigterm_removes_the_socket() {
    let home = TempHome::new();
    let mut daemon = Daemon::start(&home);
    daemon.connect_and_shake_hands(&home);
    assert!(socket_path(&home).exists());

    daemon.terminate();

    let status = wait_until(LONG, || daemon.0.try_wait().unwrap().ok_or("still running"));
    assert!(status.success(), "{status}");
    assert!(!socket_path(&home).exists());
}

#[test]
fn a_killed_daemon_leaves_no_stale_socket() {
    let home = TempHome::new();
    let mut first = Daemon::start(&home);
    first.connect_and_shake_hands(&home);
    first.0.kill().expect("SIGKILL should be sent");
    first.0.wait().expect("the daemon should be reaped");
    assert!(
        socket_path(&home).exists(),
        "SIGKILL leaves the socket file behind"
    );

    let mut second = Daemon::start(&home);

    let mut client = second.connect_and_shake_hands(&home);
    assert_eq!(client.request(&Request::Ping), Response::Pong);
}
