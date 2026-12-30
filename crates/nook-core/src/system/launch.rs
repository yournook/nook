//! Starting a step so that its command runs only once its process group is recorded.
//!
//! If the daemon were killed after the command started and before the group was recorded, the next
//! daemon would not know the group, and the command would go on. So the process first runs
//! `nook` itself, which [waits](wait) for the daemon and then becomes the command with `exec`. It
//! keeps its ID, its group, its session, its terminal, and its files. If the daemon is gone, the
//! process ends, and the command never runs.
//!
//! The two talk through a pair of sockets. That of the process is its standard input until the
//! command starts, so nothing else has to be passed on. That of the daemon closes with the daemon,
//! and no other process inherits it, see [`spawn`](crate::system::spawn).
//!
//! `nook` itself starts without any variable, and gets those of the command through the socket. Some
//! of them, such as `DYLD_INSERT_LIBRARIES` and `LD_PRELOAD`, let the system load a library into each
//! program that starts. It would be code of the project in `nook`, or the setup has yet to build it,
//! and then `nook` could not start. No list says which variables do that, so none is passed. In the
//! arguments, others could read them.
//!
//! The process waits after `exec` and not between `fork` and `exec`. There, it would still have
//! every file of the daemon, such as its lock and the sockets of the other steps, and only
//! `unsafe` code could make it wait.

pub(crate) mod program;
#[cfg(test)]
mod tests;
pub mod wait;

use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::{ExitStatus, Stdio};

use pty_process::Pts;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::process::Command;

use crate::Error;
use crate::system::error::describe_exit;
use wait::{GO, NAME, ON_TERMINAL, STARTS, WITHOUT_INPUT};

/// Where the command of a step prints to.
pub(crate) enum Output {
    /// Its standard output and its standard error. It gets no input.
    To([Stdio; 2]),
    /// A terminal, which is its input too.
    Terminal(Pts),
}

/// The command that waits in `nook` before it becomes `command`. It has no environment, see
/// [`Launch::new`].
pub(crate) fn waiting(nook: &Path, command: &Command, output: Output) -> (Command, Option<Pts>) {
    let command = command.as_std();
    let mut waits = Command::new(nook);
    waits.env_clear();
    if let Some(dir) = command.get_current_dir() {
        waits.current_dir(dir);
    }
    let (input, terminal) = match output {
        Output::To([stdout, stderr]) => {
            waits.stdout(stdout).stderr(stderr);
            (WITHOUT_INPUT, None)
        }
        Output::Terminal(terminal) => (ON_TERMINAL, Some(terminal)),
    };
    waits
        .args([NAME, input])
        .arg(command.get_program())
        .args(command.get_args());
    (waits, terminal)
}

/// What the daemon writes to let the process run `command`: the length of its environment, the
/// environment with a NUL after each name and each value, and [`GO`].
///
/// # Errors
///
/// Fails if there is a NUL in the environment, as the start of `command` itself would.
fn message(command: &std::process::Command) -> io::Result<Vec<u8>> {
    let mut environment = Vec::new();
    let variables = command.get_envs();
    for (name, value) in variables.filter_map(|(name, value)| Some((name, value?))) {
        for part in [name, value] {
            let part = CString::new(part.as_bytes()).map_err(|_| {
                let why = "nul byte found in provided data";
                io::Error::new(io::ErrorKind::InvalidInput, why)
            })?;
            environment.extend(part.into_bytes_with_nul());
        }
    }
    let len = environment.len().to_ne_bytes();
    Ok([&len[..], &environment, &[GO]].concat())
}

/// A process that waits. If this is dropped, it ends, and its command never runs.
#[derive(Debug)]
pub(crate) struct Launch {
    program: OsString,
    message: Vec<u8>,
    socket: UnixStream,
}

impl Launch {
    /// The process that waits to become `command` and has the other end of `socket`. The command gets
    /// the environment that was set for it and nothing else. Must be called inside a Tokio runtime.
    pub(crate) fn new(
        command: &Command,
        socket: std::os::unix::net::UnixStream,
    ) -> io::Result<Self> {
        let command = command.as_std();
        let message = message(command)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            program: command.get_program().to_owned(),
            message,
            socket: UnixStream::from_std(socket)?,
        })
    }

    /// Lets the command run, and waits until it does. If this is dropped before the process has got
    /// the whole message, the command never runs.
    ///
    /// # Errors
    ///
    /// Fails if the command cannot be started, as when there is no such program.
    pub(crate) async fn let_go(mut self) -> Result<Launched, Error> {
        // If the process has ended, this can fail, and the answer is empty.
        let _ = self.socket.write_all(&self.message).await;
        let mut answer = Vec::new();
        let _ = self.socket.read_to_end(&mut answer).await;
        match answer.split_first() {
            Some((&STARTS, [])) => Ok(Launched::Runs),
            Some((&STARTS, number)) => {
                let number = number.try_into().map(i32::from_ne_bytes);
                let source = number.map_or_else(io::Error::other, io::Error::from_raw_os_error);
                Err(not_started(&self.program, source))
            }
            _ => Ok(Launched::Ended {
                program: self.program,
            }),
        }
    }
}

/// What became of a process that was let go.
#[derive(Debug)]
pub(crate) enum Launched {
    /// It is the command now, or was killed right before that.
    Runs,
    /// It ended before that, and its command never ran.
    Ended { program: OsString },
}

/// That `program` never ran, because the process that was to become it ended with `status`.
pub(crate) fn never_ran(program: &OsStr, status: ExitStatus) -> Error {
    let mut why = format!("the nook that starts it {}", describe_exit(status));
    // Anybody can have sent a signal, such as the system when memory is short.
    if status.code().is_some() {
        why.push_str("; was nook replaced while the daemon ran?");
    }
    not_started(program, io::Error::other(why))
}

/// That `program` could not be started because of `source`.
pub(crate) fn not_started(program: &OsStr, source: io::Error) -> Error {
    Error::failed(
        format!("could not start {:?}", program.to_string_lossy()),
        source,
    )
}
