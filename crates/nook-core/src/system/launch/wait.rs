//! What the process of a step does before it becomes the command of the step.
//!
//! This file uses only the standard library, because `nook-test-support` builds it as a small
//! program of its own.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode, Stdio};

/// A daemon that could not keep its program can run a newer `nook` after an update, so what this
/// file and its caller say to each other must stay as it is.
pub const NAME: &str = "__launch";

/// For a command that gets a terminal, which is its standard output already.
pub const ON_TERMINAL: &str = "terminal";

pub const WITHOUT_INPUT: &str = "null";

/// The daemon writes this last, to let the command run. Before it come the length of the
/// environment as a `usize` of the system, and the environment with a NUL after each name and each
/// value.
pub const GO: u8 = b'g';

/// The answer of the process right before it becomes the command. The number of the error follows
/// if that fails.
pub const STARTS: u8 = b's';

/// Becomes the command in `args` once the daemon lets it run. The standard input is the socket to
/// the daemon. Returns only if there is no command to run.
pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    // Nobody but the daemon wants to know, and the output belongs to the command.
    let _ = become_command(args);
    ExitCode::FAILURE
}

fn become_command(mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let input = args.next().unwrap_or_default();
    let program = args.next().unwrap_or_default();
    // This copy closes when the command starts, unlike the standard input.
    let mut daemon = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    // Each of these reads fails if the daemon is gone.
    let mut len = [0; size_of::<usize>()];
    daemon.read_exact(&mut len)?;
    let mut environment = vec![0; usize::from_ne_bytes(len)];
    daemon.read_exact(&mut environment)?;
    daemon.read_exact(&mut [0])?;
    let input = if input == ON_TERMINAL {
        io::stdout().as_fd().try_clone_to_owned()?.into()
    } else {
        Stdio::null()
    };
    let mut command = Command::new(program);
    command.args(args).stdin(input).env_clear();
    let mut parts = environment.split(|&byte| byte == 0).map(OsStr::from_bytes);
    while let (Some(name), Some(value)) = (parts.next(), parts.next()) {
        command.env(name, value);
    }
    daemon.write_all(&[STARTS])?;
    let error = command.exec();
    daemon.write_all(&error.raw_os_error().unwrap_or_default().to_ne_bytes())
}
