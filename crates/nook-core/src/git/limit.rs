//! Running git with a limit, for work that nobody waits for and that must never hang.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

use crate::spawn;

/// The longest pause between two looks whether a git has ended.
const LONGEST_PAUSE: Duration = Duration::from_millis(10);

/// What holds for every git of a thread.
#[derive(Debug, Clone)]
pub(crate) struct Limit {
    /// How long one may take.
    pub(crate) each: Duration,
    /// When all of them have to be over.
    pub(crate) until: Instant,
    /// Ends the one that runs, and lets no other start after that.
    pub(crate) stop: Arc<Stop>,
    /// An existing directory for the files that they print to. No other thread may use it.
    pub(crate) printed: PathBuf,
}

/// Ends every git that has it in its [`Limit`].
#[derive(Debug, Default)]
pub(crate) struct Stop(Mutex<Running>);

#[derive(Debug, Default)]
struct Running {
    is_stopped: bool,
    /// The process groups of those that run. Nobody has waited for one of these, so no other process
    /// can have its ID.
    groups: Vec<Pid>,
}

impl Stop {
    /// Kills those that run before this returns, so that none outlives the daemon.
    pub(crate) fn stop(&self) {
        let mut running = self.running();
        running.is_stopped = true;
        for group in &running.groups {
            kill(*group);
        }
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.running().is_stopped
    }

    fn running(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts `command` in a process group of its own.
    fn start(&self, command: &mut Command) -> io::Result<(Child, Pid)> {
        let mut running = self.running();
        if running.is_stopped {
            return Err(stopped());
        }
        let child = spawn::spawn_blocking(command.process_group(0))?;
        let group = Pid::from_child(&child);
        running.groups.push(group);
        Ok((child, group))
    }

    /// The status of `child`, if it has ended.
    fn status(&self, child: &mut Child, group: Pid) -> io::Result<Option<ExitStatus>> {
        let mut running = self.running();
        let status = child.try_wait();
        if !matches!(status, Ok(None)) {
            running.groups.retain(|it| *it != group);
        }
        status
    }
}

fn kill(group: Pid) {
    // It can have ended.
    let _ = kill_process_group(group, Signal::KILL);
}

fn stopped() -> io::Error {
    io::Error::new(ErrorKind::Interrupted, "Nook stops")
}

thread_local! {
    /// That of this thread, if it is in [`limited`], and how many git it has started there.
    static LIMIT: RefCell<Option<(Limit, u32)>> = const { RefCell::new(None) };
}

/// Does `work`, in which every git keeps to the `limit`, also one that `work` does not start by
/// itself. One that does not is killed with all that it has started, and fails. Returns how many
/// were started as well.
pub(crate) fn limited<T>(limit: Limit, work: impl FnOnce() -> T) -> (T, u32) {
    /// Lets the thread start git as before, also after a panic.
    struct Leave;

    impl Drop for Leave {
        fn drop(&mut self) {
            LIMIT.set(None);
        }
    }

    LIMIT.set(Some((limit, 0)));
    let _leave = Leave;
    let done = work();
    let started = LIMIT.with_borrow(|limit| limit.as_ref().map_or(0, |(_, started)| *started));
    (done, started)
}

/// Whether the time for all git of this thread is over.
pub(crate) fn is_over() -> bool {
    LIMIT.with_borrow(|limit| {
        let limit = limit.as_ref();
        limit.is_some_and(|(limit, _)| ensure_in_time(limit.until).is_err())
    })
}

/// The limit for the next git of this thread, if there is one.
pub(super) fn of_next() -> Option<Limit> {
    LIMIT.with_borrow_mut(|limit| {
        let (limit, started) = limit.as_mut()?;
        *started += 1;
        Some(limit.clone())
    })
}

impl Limit {
    /// Runs `command` until it ends or has to.
    pub(super) fn output(&self, command: &mut Command, input: Stdio) -> io::Result<Output> {
        let end = self.until.min(Instant::now() + self.each);
        ensure_in_time(end)?;
        // Through files: a process that git leaves behind could keep a pipe open.
        let [stdout, stderr] = ["stdout", "stderr"].map(|name| self.printed.join(name));
        command
            .stdin(input)
            .stdout(File::create(&stdout)?)
            .stderr(File::create(&stderr)?);
        let (mut child, group) = self.stop.start(command)?;
        let mut pause = Duration::from_millis(1);
        let mut in_time = Ok(());
        let status = loop {
            if let Some(status) = self.stop.status(&mut child, group)? {
                break status;
            }
            if in_time.is_ok() {
                in_time = ensure_in_time(end);
                if in_time.is_err() {
                    // It goes on until it is gone.
                    kill(group);
                }
            }
            sleep(pause);
            pause = LONGEST_PAUSE.min(pause * 2);
        };
        in_time?;
        if self.stop.is_stopped() {
            return Err(stopped());
        }
        Ok(Output {
            status,
            stdout: fs::read(&stdout)?,
            stderr: fs::read(&stderr)?,
        })
    }
}

fn ensure_in_time(end: Instant) -> io::Result<()> {
    if Instant::now() >= end {
        return Err(io::Error::new(ErrorKind::TimedOut, "it took too long"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
