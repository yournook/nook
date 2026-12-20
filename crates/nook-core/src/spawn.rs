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

#![allow(
    clippy::disallowed_methods,
    reason = "the functions here hold the lock"
)]

use std::io;
use std::process::{Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use pty_process::Pty;

use crate::terminal::TerminalSize;

/// Held from the creation of the pipes of a process until it has started.
static STARTING: Mutex<()> = Mutex::new(());

fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts `command`.
pub(crate) fn spawn(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    let _starting = starting();
    command.spawn()
}

/// Starts `command` where the caller may block.
pub(crate) fn spawn_blocking(
    command: &mut std::process::Command,
) -> io::Result<std::process::Child> {
    let _starting = starting();
    command.spawn()
}

/// Runs `command` without input until it ends, and returns what it printed.
pub(crate) fn output(command: &mut std::process::Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_blocking(command)?.wait_with_output()
}

/// Starts `command` on a new terminal of `size`. The returned [`Pty`] is the other
/// end of the terminal.
pub(crate) fn spawn_on_terminal(
    command: tokio::process::Command,
    size: TerminalSize,
) -> pty_process::Result<(tokio::process::Child, Pty)> {
    let _starting = starting();
    let (pty, pts) = pty_process::open()?;
    pty.resize(size.into())?;
    let child = pty_process::Command::from(command).spawn(pts)?;
    Ok((child, pty))
}
