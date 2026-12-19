#![allow(
    clippy::missing_panics_doc,
    reason = "test helpers panic with a message instead of returning errors"
)]

use std::io;
use std::process::{Command, ExitStatus, Output};
use std::time::Duration;

use nix::unistd::{Pid, getsid};
use pty_process::{Pty, Size};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;
use tokio::time::{Instant, timeout_at};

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

/// The `stat` column of `ps`, which is empty once the process is gone.
#[must_use]
pub fn state_of(pid: u32) -> String {
    let output = run(Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Lists the processes of session `sid` except zombies. `ps` cannot tell: on
/// macOS its `sess` column is not the session ID.
#[must_use]
pub fn live_processes_in_session(sid: u32) -> Vec<Process> {
    live_processes()
        .into_iter()
        .filter(|process| session_of(process.pid) == Some(sid))
        .collect()
}

/// Returns the session ID of `pid`, or `None` if the process is gone.
///
/// The ID of a kernel thread on Linux is 0, which `rustix::process::getsid`
/// does not expect: it panics in a debug build.
#[must_use]
pub fn session_of(pid: u32) -> Option<u32> {
    let sid = getsid(Some(Pid::from_raw(pid.cast_signed()))).ok()?;
    Some(sid.as_raw().cast_unsigned())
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

/// A process on a new pseudo-terminal, started as the daemon would start an
/// interactive agent. Every process of its session is killed when it is
/// dropped.
pub struct TerminalSession {
    /// The ID of the session, its first process group, and its leader.
    pub sid: u32,
    pub child: Child,
    /// Everything that was read from the terminal so far.
    pub output: Vec<u8>,
    /// `None` once the terminal is closed.
    pty: Option<Pty>,
}

impl TerminalSession {
    /// Starts `command` on a terminal of `rows` and `cols`.
    #[must_use]
    pub fn start(command: Command, rows: u16, cols: u16) -> Self {
        let (pty, pts) = pty_process::open().expect("a pseudo-terminal should open");
        pty.resize(Size::new(rows, cols))
            .expect("the size should be set");
        let child = pty_process::Command::from(tokio::process::Command::from(command))
            .spawn(pts)
            .expect("the process should start on the terminal");
        Self {
            sid: child.id().expect("the process was not waited for"),
            child,
            output: Vec::new(),
            pty: Some(pty),
        }
    }

    fn pty(&mut self) -> &mut Pty {
        self.pty.as_mut().expect("the terminal should be open")
    }

    /// Sends `input` as if it were typed.
    pub async fn send(&mut self, input: &[u8]) {
        self.pty()
            .write_all(input)
            .await
            .expect("the terminal should take input");
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.pty()
            .resize(Size::new(rows, cols))
            .expect("the size should be set");
    }

    /// Reads once, and returns the number of bytes added to `output`.
    ///
    /// # Errors
    ///
    /// Returns the error of the read. On Linux, this is how the end of the
    /// output shows.
    pub async fn read(&mut self) -> io::Result<usize> {
        let pty = self.pty.as_mut().expect("the terminal should be open");
        pty.read_buf(&mut self.output).await
    }

    /// Reads until `done` accepts the output, and panics after `deadline`.
    pub async fn read_until(&mut self, deadline: Duration, mut done: impl FnMut(&[u8]) -> bool) {
        let deadline = Instant::now() + deadline;
        while !done(&self.output) {
            let read = timeout_at(deadline, self.read()).await;
            assert!(
                matches!(read, Ok(Ok(1..))),
                "the expected output did not come ({read:?}): {:?}",
                String::from_utf8_lossy(&self.output)
            );
        }
    }

    /// Reads until the output contains `text`.
    pub async fn read_text(&mut self, deadline: Duration, text: &str) {
        self.read_until(deadline, |output| {
            String::from_utf8_lossy(output).contains(text)
        })
        .await;
    }

    /// Waits for the process to exit while reading its output, and panics after
    /// `deadline`. On macOS, a process does not finish exiting while its
    /// terminal has unread output.
    pub async fn wait(&mut self, deadline: Duration) -> ExitStatus {
        let deadline = Instant::now() + deadline;
        let mut reading = self.pty.is_some();
        loop {
            let step = async {
                tokio::select! {
                    exit = self.child.wait() => Some(exit.expect("the process should be reaped")),
                    read = async { self.pty.as_mut()?.read_buf(&mut self.output).await.ok() }, if reading => {
                        reading = read.is_some_and(|read| read > 0);
                        None
                    }
                }
            };
            let step = timeout_at(deadline, step).await;
            assert!(
                step.is_ok(),
                "the process did not exit: {:?}",
                String::from_utf8_lossy(&self.output)
            );
            if let Ok(Some(status)) = step {
                return status;
            }
        }
    }

    /// Closes the daemon's end, which hangs up the terminal.
    pub fn close_terminal(&mut self) {
        self.pty = None;
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let pids: Vec<String> = live_processes_in_session(self.sid)
            .iter()
            .map(|process| process.pid.to_string())
            .collect();
        if !pids.is_empty() {
            let _ = Command::new("kill")
                .args(["-s", "KILL"])
                .args(pids)
                .output();
        }
    }
}
