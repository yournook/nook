#![allow(
    clippy::missing_panics_doc,
    reason = "test helpers panic with a message instead of returning errors"
)]

use std::path::Path;
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// What `lock-holder` prints once it holds the lock.
pub const LOCKED: &str = "locked";

/// What `lock-holder --spawn-child` prints before its child's PID.
pub const CHILD_PREFIX: &str = "child ";

const POLL_INTERVAL: Duration = Duration::from_millis(10);

#[must_use]
pub fn short_temp_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("nx")
        .tempdir_in("/tmp")
        .expect("a temporary directory under /tmp should be created")
}

/// Fails the test with `what` when `deadline` passes before `condition`
/// returns `Some`.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub pgid: u32,
}

/// Lists every process except zombies.
#[must_use]
pub fn live_processes() -> Vec<Process> {
    let output = run(Command::new("ps").args(["-A", "-o", "pid=,pgid=,stat="]));
    assert!(output.status.success(), "ps failed: {output:?}");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let process = Process {
                pid: fields.next()?.parse().ok()?,
                pgid: fields.next()?.parse().ok()?,
            };
            let zombie = fields.next()?.starts_with('Z');
            (!zombie).then_some(process)
        })
        .collect()
}

#[must_use]
pub fn live_process(pid: u32) -> Option<Process> {
    live_processes()
        .into_iter()
        .find(|process| process.pid == pid)
}

#[must_use]
pub fn group_members(pgid: u32) -> Vec<u32> {
    live_processes()
        .into_iter()
        .filter(|process| process.pgid == pgid)
        .map(|process| process.pid)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}

impl Signal {
    fn name(self) -> &'static str {
        match self {
            Signal::Term => "TERM",
            Signal::Kill => "KILL",
        }
    }
}

pub fn signal(pid: u32, signal: Signal) {
    kill(signal, &pid.to_string());
}

pub fn signal_group(pgid: u32, signal: Signal) {
    kill(signal, &format!("-{pgid}"));
}

fn kill(signal: Signal, target: &str) {
    let output = run(Command::new("sh").args([
        "-c",
        r#"kill -s "$1" -- "$2""#,
        "sh",
        signal.name(),
        target,
    ]));
    assert!(
        output.status.success(),
        "kill -s {} -- {target} failed: {output:?}",
        signal.name()
    );
}

pub fn run(command: &mut Command) -> Output {
    command
        .output()
        .unwrap_or_else(|error| panic!("{command:?} should start: {error}"))
}

/// Returns the first line of what `program args` prints.
#[must_use]
pub fn version_of(program: &str, args: &[&str]) -> String {
    let output = run(Command::new(program).args(args));
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().next().unwrap_or_default().trim().to_owned()
}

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

/// Fails the test if git fails, and returns its stdout with trailing
/// whitespace removed.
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

/// Sends `SIGKILL` to these process groups and processes when dropped, so a
/// failing experiment leaves no process behind.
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
            let _ = Command::new("sh")
                .args(["-c", r#"kill -s KILL -- "$1" 2>/dev/null"#, "sh", &target])
                .status();
        }
    }
}
