//! Tests of `nook daemon run`: the single-instance lock and shutdown.

use std::fs::{File, TryLockError};
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::Duration;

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
