//! Starting processes one at a time, so that none inherits a pipe of another.
//!
//! macOS cannot create a pipe that is close-on-exec from the beginning. The
//! standard library sets the flag right after, and `pty-process` does the same
//! for a terminal. A process that another thread starts in between inherits the
//! pipe and keeps it open. Whoever reads the pipe to its end then waits for that
//! process as well, which can be an agent that runs for hours.
//!
//! Clippy refuses every other way to start a process in this crate, see
//! `clippy.toml`. One that starts outside the lock could inherit any pipe.

use std::cell::Cell;
use std::io::{self, PipeReader, PipeWriter};
use std::ops::{Deref, DerefMut};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Output, Stdio};

#[cfg(not(test))]
use std::sync::{Mutex, MutexGuard, PoisonError};

use nook_protocol::terminal::TerminalSize;
use pty_process::{Pts, Pty};
use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};

#[cfg(not(target_os = "linux"))]
use crate::system::left::trace_pipe;

/// Held from the creation of the pipes of a process until it has started.
#[cfg(not(test))]
static STARTING: Mutex<()> = Mutex::new(());

#[cfg(not(test))]
fn alone() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

// The helpers of the unit tests start processes too, from the threads of other tests.
#[cfg(test)]
use nook_test_support::starting as alone;

thread_local! {
    /// How many [`Quick`] ones this thread holds.
    static QUICK: Cell<u32> = const { Cell::new(0) };
}

/// The guard of a lock that everybody needs, so nobody may wait for a program while they hold it.
/// A thread that starts one then panics, unless this is a release.
pub(crate) struct Quick<G>(G);

impl<G> Quick<G> {
    pub(crate) fn new(guard: G) -> Self {
        QUICK.set(QUICK.get() + 1);
        Self(guard)
    }
}

impl<G> Drop for Quick<G> {
    fn drop(&mut self) {
        QUICK.set(QUICK.get() - 1);
    }
}

impl<G: Deref> Deref for Quick<G> {
    type Target = G::Target;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<G: DerefMut> DerefMut for Quick<G> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

fn starting() -> impl Sized {
    debug_assert_eq!(
        QUICK.get(),
        0,
        "a program starts while others wait for a lock"
    );
    alone()
}

/// Starts `command`.
#[expect(clippy::disallowed_methods, reason = "it holds the lock")]
pub(crate) fn spawn(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    let _starting = starting();
    command.spawn()
}

/// Starts `command` where the caller may block.
#[expect(clippy::disallowed_methods, reason = "it holds the lock")]
pub(crate) fn spawn_blocking(
    command: &mut std::process::Command,
) -> io::Result<std::process::Child> {
    let _starting = starting();
    command.spawn()
}

/// Runs `command` without input until it ends, and returns what it printed.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn output(command: &mut std::process::Command) -> io::Result<Output> {
    output_with(command, Stdio::null())
}

/// Runs `command` with `input` until it ends, and returns what it printed.
pub(crate) fn output_with(command: &mut std::process::Command, input: Stdio) -> io::Result<Output> {
    command
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_blocking(command)?.wait_with_output()
}

/// Opens a pipe, neither end of which another process inherits by itself.
pub(crate) fn pipe() -> io::Result<(PipeReader, PipeWriter)> {
    let _starting = starting();
    io::pipe()
}

/// Opens a terminal of `size`: the end that Nook reads, and the one for a process.
pub(crate) fn open_terminal(size: TerminalSize) -> io::Result<(Pty, Pts)> {
    let _starting = starting();
    let (pty, pts) = pty_process::open().map_err(as_io)?;
    pty.resize(size_of(size)).map_err(as_io)?;
    Ok((pty, pts))
}

pub(crate) fn size_of(size: TerminalSize) -> pty_process::Size {
    pty_process::Size::new(size.rows.get(), size.cols.get())
}

/// Starts `command` as the leader of a new process group without input. With a `terminal`,
/// it leads a new session as well, and the terminal is its standard input, output, and
/// error.
///
/// It and everything that it starts inherit the write end of the pipe that is returned. On macOS,
/// that has the name `pipe` until it is open. No other process may use the name.
pub(crate) fn spawn_leader(
    command: tokio::process::Command,
    terminal: Option<Pts>,
    pipe: &Path,
) -> io::Result<(tokio::process::Child, PipeReader)> {
    let _starting = starting();
    start_leader(command, terminal, None, pipe)
}

/// Like [`spawn_leader`], but its standard input is one end of a pair of sockets, also with a
/// `terminal`. The other end is returned. No other process inherits either.
pub(crate) fn spawn_leader_with_socket(
    command: tokio::process::Command,
    terminal: Option<Pts>,
    pipe: &Path,
) -> io::Result<(tokio::process::Child, PipeReader, UnixStream)> {
    let _starting = starting();
    let (ours, its) = UnixStream::pair()?;
    let (child, reader) = start_leader(command, terminal, Some(its.into()), pipe)?;
    Ok((child, reader, ours))
}

/// A pipe for the trace of a step. On Linux, it has a mark also without a name.
#[cfg(target_os = "linux")]
fn trace_pipe(_name: &Path) -> io::Result<(PipeReader, PipeWriter)> {
    io::pipe()
}

/// Does what [`spawn_leader`] says, for a caller that holds the lock.
fn start_leader(
    mut command: tokio::process::Command,
    terminal: Option<Pts>,
    input: Option<OwnedFd>,
    pipe: &Path,
) -> io::Result<(tokio::process::Child, PipeReader)> {
    let (reader, writer) = trace_pipe(pipe)?;
    // Scripts use the numbers below 10 for files of their own.
    let writer = fcntl_dupfd_cloexec(&writer, 10)?;
    // Under the lock, only this process can inherit it.
    fcntl_setfd(&writer, FdFlags::empty())?;
    #[expect(clippy::disallowed_methods, reason = "the caller holds the lock")]
    let child = if let Some(terminal) = terminal {
        // The new session is a new process group already. Asking for both fails.
        let mut command = pty_process::Command::from(command);
        if let Some(input) = input {
            command = command.stdin(input);
        }
        command.spawn(terminal).map_err(as_io)
    } else {
        let input = input.map_or_else(Stdio::null, Stdio::from);
        command.process_group(0).stdin(input).spawn()
    }?;
    Ok((child, reader))
}

fn as_io(error: pty_process::Error) -> io::Error {
    match error {
        pty_process::Error::Io(error) => error,
        error => io::Error::other(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn a_program_starts_only_after_the_lock_that_everybody_needs() {
        let lock = Mutex::new(1);
        let mut quick = Quick::new(lock.lock().unwrap());
        *quick += 1;
        assert_eq!(*quick, 2);
        drop(quick);

        assert!(output(&mut Command::new("true")).unwrap().status.success());
    }

    #[test]
    #[should_panic(expected = "a program starts while others wait for a lock")]
    fn no_program_starts_under_the_lock_that_everybody_needs() {
        let lock = Mutex::new(());
        let _quick = Quick::new(lock.lock().unwrap());

        drop(output(&mut Command::new("true")));
    }
}
