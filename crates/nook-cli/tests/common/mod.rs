//! Helpers that several tests of the commands and of the daemon share.

#![allow(
    dead_code,
    reason = "each file of tests has this module for itself, and none uses all of it"
)]

pub mod own_nook;

use std::fs::{File, TryLockError};
use std::path::Path;
use std::process::Output;
use std::thread;
use std::time::{Duration, Instant};

use nook_client::Attempt;
use nook_core::daemon::LockHolder;
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{ErrorCode, Request, Response};
use nook_core::task::TaskId;
use nook_test_support::{TempHome, TestRepo, wait_until};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::{Value, json};

pub const LONG: Duration = Duration::from_secs(30);

/// The project that most tests register.
pub fn project() -> ProjectName {
    "app".parse().expect("the name is valid")
}

#[track_caller]
pub fn task_id(id: u64) -> TaskId {
    TaskId::new(id).expect("a task ID is not 0")
}

/// A repository with one commit in the directory `name` of `home`.
pub fn repo(home: &TempHome, name: &str) -> TestRepo {
    let repo = TestRepo::init(home.path().join(name));
    repo.write("README", "hi").commit("init");
    repo
}

/// The standard output of a nook that succeeded.
#[track_caller]
pub fn succeed(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Whether the daemon records `event` when it likes, after a run has ended: where the branch is, and
/// what somebody added to it. A test that compares the events before and after something leaves these
/// out.
pub fn is_about_the_branch(event: &Event) -> bool {
    matches!(event, Event::BranchLeft(_) | Event::CommitsFound(_))
}

/// What `nook status <id> --json` printed, but for what the daemon finds out when it likes, so that it
/// can be another a moment later: what the worktree takes on the disk, and the conflicts with others.
#[track_caller]
pub fn all_but_what_is_looked_up(printed: &str) -> Value {
    let mut status: Value = serde_json::from_str(printed).expect("the output is JSON");
    let task = status["task"].as_object_mut().expect("it is about a task");
    for field in ["disk", "conflicts"] {
        task.remove(field).expect("it has the field, also if null");
    }
    status
}

/// Waits for `limit` until `is_so` holds for the `task` of `nook status <id> --json`, which `status`
/// runs, and returns that.
///
/// Until then, only the daemon is asked, from this process. A command every 10 ms would keep a
/// processor busy, and slow down the task that is waited for. If the daemon does not say it, such as
/// after a crash, the command is run, which starts one.
#[track_caller]
pub fn wait_for_details(
    limit: Duration,
    home: &TempHome,
    id: u64,
    status: impl Fn() -> Value,
    is_so: impl Fn(&Value) -> bool,
) -> Value {
    wait_until(limit, || {
        if let Some(details) = details_from_daemon(home, id).filter(|details| !is_so(details)) {
            return Err(details);
        }
        let details = status();
        if is_so(&details) {
            Ok(details)
        } else {
            Err(details)
        }
    })
}

/// Waits until the daemon has recorded all about the last run of task `id`. What somebody commits
/// after that is by a person.
#[track_caller]
pub fn wait_until_over(home: &TempHome, id: u64) {
    let connection = nook_client::attempt(NookDir::new(home.nook_dir()));
    let Ok(Attempt::Ready(mut connection)) = connection else {
        panic!("the daemon should answer");
    };
    let wait = Request::Wait {
        project: project(),
        task: task_id(id),
    };
    let ended = connection.request(&wait);
    assert!(matches!(ended, Ok(Response::Task { .. })), "{ended:?}");
}

/// What the daemon that runs says about task `id`, or `None` if it does not say it.
fn details_from_daemon(home: &TempHome, id: u64) -> Option<Value> {
    let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(NookDir::new(home.nook_dir()))
    else {
        return None;
    };
    let details = connection.task_details(project(), task_id(id)).ok()?;
    Some(serde_json::to_value(details).expect("the details are JSON"))
}

/// The standard error of a nook that failed.
#[track_caller]
pub fn fail(output: &Output) -> String {
    assert!(!output.status.success(), "nook should fail");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The call of the tool with which an agent runs `command`.
pub fn bash(command: &str) -> (&'static str, Value) {
    ("Bash", json!({ "command": command }))
}

/// Lets a script go on that waits until there is a file `gate`.
#[track_caller]
pub fn open_gate(gate: &Path) {
    std::fs::write(gate, "").expect("the gate should open");
}

#[track_caller]
pub fn error_code(response: Response) -> ErrorCode {
    match response {
        Response::Error { code, .. } => code,
        other => panic!("expected an error, got {other:?}"),
    }
}

#[track_caller]
pub fn assert_lock_is_held(home: &TempHome) {
    let path = home.nook_dir().join("daemon.lock");
    let file = File::open(path).expect("the lock file should exist");
    assert!(
        matches!(file.try_lock(), Err(TryLockError::WouldBlock)),
        "the lock should be held"
    );
}

/// The pid that the lock file holds, if it holds one.
pub fn pid_in_lock(home: &TempHome) -> Option<Pid> {
    let content = std::fs::read_to_string(home.nook_dir().join("daemon.lock")).ok()?;
    Pid::from_raw(content.trim().parse().ok()?)
}

/// The ID of the daemon that holds the lock of the data directory `nook`. The file keeps it when
/// the daemon has ended, and then another process can have it, which must not get a signal.
pub fn running_daemon(nook: &Path) -> Option<Pid> {
    match LockHolder::find(&NookDir::new(nook)) {
        Ok(LockHolder::Daemon(pid)) => pid,
        Ok(LockHolder::Nobody) | Err(_) => None,
    }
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
        let nook = self.0.nook_dir();
        if thread::panicking() {
            // It goes with the directory, and often only this says why the test failed.
            let log = std::fs::read_to_string(NookDir::new(&nook).daemon_log()).unwrap_or_default();
            let lines: Vec<_> = log.lines().rev().take(60).collect();
            eprintln!("the end of the log of the daemon:");
            lines.iter().rev().for_each(|line| eprintln!("{line}"));
        }
        let Some(pid) = running_daemon(&nook) else {
            return;
        };
        let deadline = Instant::now() + LONG;
        // An error means the daemon is already gone.
        let _ = kill_process(pid, Signal::TERM);
        while is_alive(pid) {
            if Instant::now() >= deadline {
                if running_daemon(&nook) == Some(pid) {
                    let _ = kill_process(pid, Signal::KILL);
                }
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
