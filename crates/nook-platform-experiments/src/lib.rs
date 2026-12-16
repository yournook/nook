#![allow(
    clippy::missing_panics_doc,
    reason = "test helpers panic with a message instead of returning errors"
)]

use std::process::{Command, Output};

/// What `lock-holder` prints once it holds the lock.
pub const LOCKED: &str = "locked";

/// What `lock-holder --spawn-child` prints before its child's PID.
pub const CHILD_PREFIX: &str = "child ";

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

/// Sends `SIGTERM` to every process in process group `pgid`. Use
/// `nook_test_support::kill_process_group` for `SIGKILL`.
pub fn term_group(pgid: u32) {
    kill(Signal::Term, &format!("-{pgid}"));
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
