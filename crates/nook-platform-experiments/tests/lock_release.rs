//! Experiment 2 (#9): is a lock taken with `File::lock` (`flock`) released as
//! soon as its holder is killed with `SIGKILL`?

use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Instant;

use nook_platform_experiments::{
    KillOnDrop, live_process, os_version, report, short_temp_dir, signal,
};

const EXPERIMENT: &str = "lock-release";

fn start_holder(lock: &Path, spawn_child: bool) -> (Child, BufReader<ChildStdout>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lock-holder"));
    command
        .arg(lock)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    if spawn_child {
        command.arg("--spawn-child");
    }
    let mut holder = command.spawn().expect("the lock holder should start");
    let stdout = BufReader::new(holder.stdout.take().expect("stdout is piped"));
    (holder, stdout)
}

fn read_line(stdout: &mut BufReader<ChildStdout>) -> String {
    let mut line = String::new();
    // Blocks until the holder prints the line: an event, not a sleep.
    stdout
        .read_line(&mut line)
        .expect("the holder's output should be read");
    line.trim_end().to_owned()
}

fn assert_locked(lock: &Path) {
    let file = File::open(lock).expect("the lock file should open");
    match file.try_lock() {
        Err(TryLockError::WouldBlock) => {}
        other => panic!("the lock should be held by the holder, got {other:?}"),
    }
}

/// Kills the holder with `SIGKILL`, reaps it, and reports how long the first
/// attempt to take the lock afterwards took.
fn kill_and_take(mut holder: Child, lock: &Path) {
    signal(holder.id(), "KILL");
    holder.wait().expect("the holder should be reaped");
    let file = File::open(lock).expect("the lock file should open");
    let start = Instant::now();
    file.try_lock()
        .expect("the lock should be free right after its holder was killed");
    report(
        EXPERIMENT,
        &format!(
            "first try_lock after SIGKILL succeeded in {:?}",
            start.elapsed()
        ),
    );
}

#[test]
fn a_lock_is_free_as_soon_as_its_holder_is_killed() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let dir = short_temp_dir();
    let lock = dir.path().join("daemon.lock");
    let (holder, mut stdout) = start_holder(&lock, false);
    let _cleanup = KillOnDrop {
        groups: Vec::new(),
        pids: vec![holder.id()],
    };
    assert_eq!(read_line(&mut stdout), "locked");
    assert_locked(&lock);

    kill_and_take(holder, &lock);
}

#[test]
fn a_child_of_the_holder_does_not_keep_the_lock() {
    let dir = short_temp_dir();
    let lock = dir.path().join("daemon.lock");
    let (holder, mut stdout) = start_holder(&lock, true);
    let child: u32 = read_line(&mut stdout)
        .strip_prefix("child ")
        .expect("the holder should print its child's PID")
        .parse()
        .expect("the child's PID should be a number");
    let _cleanup = KillOnDrop {
        groups: vec![child],
        pids: vec![holder.id()],
    };
    assert_eq!(read_line(&mut stdout), "locked");
    assert_locked(&lock);

    kill_and_take(holder, &lock);
    assert!(
        live_process(child).is_some(),
        "the child should still run, so the lock was not kept by it"
    );
    report(
        EXPERIMENT,
        "a child started with Command (O_CLOEXEC) does not keep the lock after its parent is killed",
    );
}
