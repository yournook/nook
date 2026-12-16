//! Experiments that check the behavior of macOS, Linux, and Git that Phase 1
//! relies on (#40).
//!
//! Each experiment is a test in `tests/`. The tests print what they observe,
//! and `docs/platform-behavior.md` records the results. This library holds the
//! few helpers the experiments share. It is self-contained on purpose: the
//! experiments must not depend on the code whose assumptions they check.
#![allow(
    clippy::missing_panics_doc,
    reason = "test helpers panic with a message instead of returning errors"
)]

use std::path::Path;
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// How often [`wait_until`] polls its condition.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Creates a temporary directory with a short path under `/tmp`.
#[must_use]
pub fn short_temp_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("nx")
        .tempdir_in("/tmp")
        .expect("a temporary directory under /tmp should be created")
}

/// Polls `condition` until it returns `Some`, and returns that value.
///
/// Fails the test with `what` and the time waited when `deadline` passes.
pub fn wait_until<T>(
    deadline: Duration,
    what: &str,
    mut condition: impl FnMut() -> Option<T>,
) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = condition() {
            return value;
        }
        assert!(
            start.elapsed() < deadline,
            "timed out after {deadline:?} waiting for {what}"
        );
        thread::sleep(POLL_INTERVAL);
    }
}

/// A process as `ps` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub pgid: u32,
    /// The process state; it starts with `Z` for a zombie.
    pub state: String,
}

/// Lists every process that is not a zombie.
#[must_use]
pub fn live_processes() -> Vec<Process> {
    let output = run(Command::new("ps").args(["-A", "-o", "pid=,pgid=,stat="]));
    assert!(output.status.success(), "ps failed: {output:?}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some(Process {
                pid: fields.next()?.parse().ok()?,
                pgid: fields.next()?.parse().ok()?,
                state: fields.next()?.to_owned(),
            })
        })
        .filter(|process| !process.state.starts_with('Z'))
        .collect()
}

/// Returns the live process with `pid`, if there is one.
#[must_use]
pub fn live_process(pid: u32) -> Option<Process> {
    live_processes()
        .into_iter()
        .find(|process| process.pid == pid)
}

/// Returns the PIDs of the live processes in process group `pgid`.
#[must_use]
pub fn group_members(pgid: u32) -> Vec<u32> {
    live_processes()
        .into_iter()
        .filter(|process| process.pgid == pgid)
        .map(|process| process.pid)
        .collect()
}

/// Sends `signal` (for example `TERM`) to the process `pid`.
pub fn signal(pid: u32, signal: &str) {
    kill(signal, &pid.to_string());
}

/// Sends `signal` (for example `TERM`) to every process in group `pgid`.
pub fn signal_group(pgid: u32, signal: &str) {
    kill(signal, &format!("-{pgid}"));
}

fn kill(signal: &str, target: &str) {
    // The shell's `kill` builtin takes a negative PID as a process group on
    // both platforms.
    let output =
        run(Command::new("sh").args(["-c", r#"kill -s "$1" -- "$2""#, "sh", signal, target]));
    assert!(
        output.status.success(),
        "kill -s {signal} -- {target} failed: {output:?}"
    );
}

/// Runs `command` and returns its output.
pub fn run(command: &mut Command) -> Output {
    command
        .output()
        .unwrap_or_else(|error| panic!("{command:?} should start: {error}"))
}

/// Returns the first line that `program --version` (or `args`) prints.
#[must_use]
pub fn version_of(program: &str, args: &[&str]) -> String {
    let output = run(Command::new(program).args(args));
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().next().unwrap_or_default().trim().to_owned()
}

/// Describes the operating system, for the experiments' reports.
#[must_use]
pub fn os_version() -> String {
    if cfg!(target_os = "macos") {
        let name = version_of("sw_vers", &["-productName"]);
        let version = version_of("sw_vers", &["-productVersion"]);
        let kernel = version_of("uname", &["-r"]);
        format!("{name} {version} (Darwin {kernel})")
    } else {
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let name = release
            .lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
            .unwrap_or("unknown")
            .trim_matches('"')
            .to_owned();
        let kernel = version_of("uname", &["-r"]);
        format!("{name} (Linux {kernel})")
    }
}

/// Prints one result line of an experiment, so that CI logs show it.
pub fn report(experiment: &str, finding: &str) {
    println!("[{experiment}] {finding}");
}

/// A `git` command isolated from the developer's configuration.
#[must_use]
pub fn git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    for var in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
    ] {
        command.env_remove(var);
    }
    command
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Nook Test")
        .env("GIT_AUTHOR_EMAIL", "test@nook.invalid")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_NAME", "Nook Test")
        .env("GIT_COMMITTER_EMAIL", "test@nook.invalid")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .env("LC_ALL", "C");
    command
}

/// Runs git in `dir`, fails the test if git fails, and returns its stdout
/// without the trailing newline.
#[allow(
    clippy::must_use_candidate,
    reason = "callers often run git only for its effect"
)]
pub fn git_ok(dir: &Path, args: &[&str]) -> String {
    let output = run(git(dir).args(args));
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_owned()
}

/// Creates a repository at `dir` with one commit on `main`.
pub fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("the repository directory should be created");
    git_ok(dir, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(dir.join("README"), "experiment\n").expect("README should be written");
    git_ok(dir, &["add", "README"]);
    git_ok(dir, &["commit", "--quiet", "-m", "Initial commit"]);
}

/// Sends `SIGKILL` to the listed process groups and processes when dropped,
/// so that a failing experiment leaves no process behind.
#[derive(Debug, Default)]
pub struct KillOnDrop {
    pub groups: Vec<u32>,
    pub pids: Vec<u32>,
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let targets = self
            .groups
            .iter()
            .map(|pgid| format!("-{pgid}"))
            .chain(self.pids.iter().map(ToString::to_string));
        for target in targets {
            // The process may be gone already; that is the goal.
            let _ = Command::new("sh")
                .args(["-c", r#"kill -s KILL -- "$1" 2>/dev/null"#, "sh", &target])
                .status();
        }
    }
}
