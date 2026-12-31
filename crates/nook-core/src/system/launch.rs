//! Starting a step so that its command runs only once its process group is recorded. If the daemon
//! were killed in between, the next one would not know the group, and the command would go on.
//!
//! So the process first runs `nook` itself, which [waits](wait) for the daemon and then becomes the
//! command with `exec`. It keeps its ID, group, session, terminal, and files. The two talk through
//! a pair of sockets, and that of the process is its standard input until the command starts. If
//! the daemon is gone, its socket is closed, and the command never runs. No other process inherits
//! that one, see [`spawn`](crate::system::spawn).
//!
//! `nook` starts without any variable, and gets those of the command through the socket. Some, such
//! as `DYLD_INSERT_LIBRARIES` and `LD_PRELOAD`, let the system load a library into each program
//! that starts, which would be code of the project in `nook`. In the arguments, others could read
//! them.
//!
//! The process waits after `exec`, because between `fork` and `exec` it would still have every file
//! of the daemon, such as its lock.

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

pub(crate) enum Output {
    // Standard output and standard error, without an input.
    To([Stdio; 2]),
    Terminal(Pts),
}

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

/// The length of the environment, the environment with a NUL after each name and each value, and
/// [`GO`].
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

/// If this is dropped, the command never runs.
#[derive(Debug)]
pub(crate) struct Launch {
    program: OsString,
    message: Vec<u8>,
    socket: UnixStream,
}

impl Launch {
    /// The other end of `socket` goes to the process. The command gets only the environment that
    /// was set for it. Must be called inside a Tokio runtime.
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

    /// Waits until the command runs. If this is dropped before the process has got the whole
    /// message, the command never runs.
    pub(crate) async fn let_go(mut self) -> Result<Launched, Error> {
        // Fails if the process has ended. The answer is empty then.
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

#[derive(Debug)]
pub(crate) enum Launched {
    /// It is the command now, or was killed right before that.
    Runs,
    /// It ended before that, and its command never ran.
    Ended { program: OsString },
}

pub(crate) fn never_ran(program: &OsStr, status: ExitStatus) -> Error {
    let mut why = format!("the nook that starts it {}", describe_exit(status));
    // Anybody can have sent a signal, such as the system when memory is short.
    if status.code().is_some() {
        why.push_str("; was nook replaced while the daemon ran?");
    }
    not_started(program, io::Error::other(why))
}

pub(crate) fn not_started(program: &OsStr, source: io::Error) -> Error {
    Error::failed(
        format!("could not start {:?}", program.to_string_lossy()),
        source,
    )
}
