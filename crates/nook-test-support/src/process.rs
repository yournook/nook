use std::io;
use std::os::unix::process::parent_id;
use std::process::{Command, Output, Stdio, exit};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// Held while a process starts. See [`starting`].
static STARTING: Mutex<()> = Mutex::new(());

/// Waits until no other process starts, and lets none start until the guard is dropped.
///
/// The helpers hold it for each process that they start, and so does `nook-core` in its unit
/// tests. While it starts a step, every process that starts inherits a pipe that tells it
/// what the step has left. A `git` of another test would then look like one of the step.
pub fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `command`, whose input is set, until it ends, and returns what it printed. Like
/// [`Command::output`], but starts it alone.
pub(crate) fn output(command: &mut Command) -> io::Result<Output> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = {
        let _starting = starting();
        command.spawn()
    };
    child?.wait_with_output()
}

/// Ends this process with code 1 once its parent is gone. For a test binary that a test
/// runs again as another process, such as a daemon, which would outlive a killed test.
pub fn end_with_the_parent() {
    let parent = parent_id();
    thread::spawn(move || {
        while parent_id() == parent {
            thread::sleep(Duration::from_millis(100));
        }
        exit(1);
    });
}

/// Returns the pids of the processes that `parent` has started and that are
/// still alive.
///
/// # Panics
///
/// Panics if `ps` cannot run.
#[must_use]
pub fn child_processes(parent: u32) -> Vec<u32> {
    let mut ps = Command::new("ps");
    ps.args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "stat="]);
    let output = output(ps.stdin(Stdio::null())).expect("ps should run");
    assert!(output.status.success(), "ps failed");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let process: u32 = columns.next()?.parse().ok()?;
            let owner: u32 = columns.next()?.parse().ok()?;
            let state = columns.next()?;
            (owner == parent && !state.starts_with('Z')).then_some(process)
        })
        .collect()
}

/// Returns the pids of the processes in process group `pgid` that are still
/// alive. Zombies, which have exited and only wait to be reaped, are left out.
///
/// # Panics
///
/// Panics if `ps` cannot run.
#[must_use]
pub fn live_processes_in_group(pgid: u32) -> Vec<u32> {
    let mut ps = Command::new("ps");
    ps.args(["-A", "-o", "pid=", "-o", "pgid=", "-o", "stat="]);
    let output = output(ps.stdin(Stdio::null())).expect("ps should run");
    assert!(
        output.status.success(),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let process: u32 = columns.next()?.parse().ok()?;
            let group: u32 = columns.next()?.parse().ok()?;
            let state = columns.next()?;
            (group == pgid && !state.starts_with('Z')).then_some(process)
        })
        .collect()
}

/// Sends `SIGKILL` to every process in process group `pgid`. Does nothing if
/// the group is already gone.
///
/// # Panics
///
/// Panics if `kill` cannot run.
pub fn kill_process_group(pgid: u32) {
    let mut kill = Command::new("kill");
    kill.args(["-s", "KILL", "--"]).arg(format!("-{pgid}"));
    output(kill.stdin(Stdio::null())).expect("kill should run");
}

/// The standard error of a command as text.
#[must_use]
pub fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The standard output of a command as text.
#[must_use]
pub fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
