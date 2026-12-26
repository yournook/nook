//! What the process of a step does before it becomes the command of the step.
//!
//! This file uses only the standard library, because `nook-test-support` builds it as a small
//! program of its own for the tests that run without the program `nook`.

use std::ffi::OsString;
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode, Stdio};

/// The first argument of `nook` in such a process. If a daemon could not keep
/// its program, it can run a newer `nook` after an update, so what this file and its caller say to
/// each other must stay as it is.
pub const NAME: &str = "__launch";

/// The second argument if the command gets a terminal, which is then its standard output already.
pub const ON_TERMINAL: &str = "terminal";

/// The second argument if the command gets no input.
pub const WITHOUT_INPUT: &str = "null";

/// What the daemon writes to let the command run.
pub const GO: u8 = b'g';

/// What the process answers right before it becomes the command. After it comes the number of the
/// error if that fails, and otherwise nothing.
pub const STARTS: u8 = b's';

/// Waits until the daemon lets the command in `args` run, and becomes it. The standard input is
/// the socket to the daemon. This returns only if there is no command to run: the daemon is gone,
/// has given the command up, or gets to know why it cannot start.
pub fn run(args: impl Iterator<Item = OsString>) -> ExitCode {
    // Nobody but the daemon wants to know, and the output belongs to the command.
    let _ = become_command(args);
    ExitCode::FAILURE
}

fn become_command(mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let input = args.next().unwrap_or_default();
    let program = args.next().unwrap_or_default();
    // This copy closes when the command starts, unlike the standard input, which is replaced then.
    let mut daemon = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    // Fails at the end of the input, which comes when the daemon is gone.
    daemon.read_exact(&mut [0])?;
    let input = if input == ON_TERMINAL {
        io::stdout().as_fd().try_clone_to_owned()?.into()
    } else {
        Stdio::null()
    };
    let mut command = Command::new(program);
    command.args(args).stdin(input);
    daemon.write_all(&[STARTS])?;
    let error = command.exec();
    daemon.write_all(&error.raw_os_error().unwrap_or_default().to_ne_bytes())
}
