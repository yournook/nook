//! Helpers for tests of commands that start a daemon in the background.

use std::thread;
use std::time::{Duration, Instant};

use nook_test_support::TempHome;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

pub const LONG: Duration = Duration::from_secs(30);

/// The pid that the lock file holds, if it holds one.
pub fn pid_in_lock(home: &TempHome) -> Option<Pid> {
    let content = std::fs::read_to_string(home.nook_dir().join("daemon.lock")).ok()?;
    Pid::from_raw(content.trim().parse().ok()?)
}

pub fn is_alive(pid: Pid) -> bool {
    test_kill_process(pid).is_ok()
}

/// Stops the daemon that a command started when the guard is dropped, so a
/// failing test leaves none behind. The daemon is not the test's child, so
/// the test finds it by the pid in its lock file.
pub struct StopDaemon<'a>(pub &'a TempHome);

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
