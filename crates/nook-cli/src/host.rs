//! `nook --host`: work with the daemon of another machine, over SSH.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::{Context, bail};
use nook_client::ssh::{EXIT_NO_DAEMON, Failure, Host};
use nook_client::text::one_line;
use nook_client::{self as client, Address, Attempt, Connection, Refusal};
use nook_core::records::status::TaskReport;
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::{self, NookDir};

use crate::project::ProjectCommand;
use crate::{Command, current_dir};

/// How long to wait before a lost connection is tried again. Each try is a login on the other
/// machine, and some machines lock out who tries too often.
const RETRY: Duration = Duration::from_secs(5);

/// Where the daemon for `command` is. With the name of a `host`, this logs in there, which
/// may ask the user something.
pub fn address(host: Option<&str>, command: Option<&Command>) -> anyhow::Result<Address> {
    let nook = NookDir::from_home()?;
    // `nook ui` is about this machine also with a host, so nobody has to log in there.
    let is_about_here = matches!(command, Some(Command::Ui(_)));
    let Some(name) = host.filter(|_| !is_about_here) else {
        return Ok(nook.into());
    };
    let host = Host::new(name, &nook)?;
    let only_there = match command {
        Some(Command::Init(_)) => "nook init",
        Some(Command::Project {
            action: ProjectCommand::Relocate { .. },
        }) => "nook project relocate",
        Some(Command::Daemon { .. }) => "nook daemon",
        Some(Command::Itself { .. }) => "nook self",
        Some(Command::Hook(_)) => "nook hook",
        _ => {
            paths::create(&nook)
                .with_context(|| format!("could not create {}", nook.root().display()))?;
            host.sign_in()?;
            return Ok(Address::Ssh(host));
        }
    };
    bail!("`{only_there}` does not work with --host; log in to {host} and run it there");
}

/// Connects to the daemon, which is started if none runs. If nook is not installed on the
/// other machine, this offers to install it.
pub fn connect(daemon: &Address) -> anyhow::Result<Connection> {
    let (error, host) = match (client::connect(daemon), daemon) {
        (Err(error), Address::Ssh(host)) => (error, host),
        (connected, _) => return connected,
    };
    let is_missing = matches!(error.downcast_ref(), Some(Failure::NotInstalled(_)));
    if !is_missing || !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(error);
    }
    // The standard output may go to a file.
    eprint!(
        "Nook is not installed on {host}. Install it there into ~/.local/bin, with the \
         install.sh of its releases? [y/N] "
    );
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        return Err(error);
    }
    host.install()?;
    // It is not asked again. A download that failed leaves nook missing.
    client::connect(daemon)
}

/// The current directory, as the daemon of `connection` can be asked about it. On another
/// machine, a directory in the home of the user is the same one in their home there.
pub fn dir_there(daemon: &Address, connection: &mut Connection) -> anyhow::Result<PathBuf> {
    let dir = current_dir()?;
    if matches!(daemon, Address::Local(_)) {
        return Ok(dir);
    }
    // The current directory has no links in it.
    let here = std::env::home_dir().and_then(|home| home.canonicalize().ok());
    let there = connection.projects(None)?.home;
    Ok(in_home(dir, here.as_deref(), there.as_deref()))
}

fn in_home(dir: PathBuf, here: Option<&Path>, there: Option<&Path>) -> PathBuf {
    let within = here.and_then(|home| dir.strip_prefix(home).ok());
    match (within, there) {
        (Some(within), Some(there)) => there.components().chain(within.components()).collect(),
        _ => dir,
    }
}

/// Sends `wait`, which is answered once a task has ended. If the connection to another
/// machine breaks meanwhile, this connects again and goes on waiting, because the task goes
/// on too.
pub fn wait(
    daemon: &Address,
    mut connection: Connection,
    wait: &Request,
) -> anyhow::Result<TaskReport> {
    loop {
        let lost = match (connection.request_task(wait), daemon) {
            (Err(error), Address::Ssh(_)) if !Refusal::is_reason_of(&error) => error,
            (answer, _) => return answer,
        };
        eprintln!("the connection was lost; connecting again");
        let mut said = String::new();
        connection = loop {
            match client::attempt(daemon) {
                Ok(Attempt::Ready(connection)) => break connection,
                // The network may come back. If it is something else, such as a key that has to
                // be unlocked, only the user can help.
                Err(error) => rest(format!("{error:#}"), &mut said),
                Ok(_) => return Err(lost),
            }
        };
    }
}

/// Waits before the next try, and says `why` there has to be one, unless that is what was
/// `said` last.
fn rest(why: String, said: &mut String) {
    if why != *said {
        eprintln!("{}; trying again", one_line(&why));
        *said = why;
    }
    thread::sleep(RETRY);
}

/// Sends `interrupt`, which stops the agent of a task. If another machine cannot be reached
/// now, this says why and goes on trying, also while the connection of [`wait`] is fine.
pub fn interrupt(daemon: &Address, interrupt: &Request) -> anyhow::Result<()> {
    let mut said = String::new();
    loop {
        let answer = client::connect(daemon).and_then(|mut it| it.request(interrupt));
        let error = match answer {
            Ok(Response::InterruptRequested) => return Ok(()),
            Ok(other) => return Err(client::unexpected(other)),
            Err(error) => error,
        };
        let stays = Failure::stays(&error) || Refusal::is_reason_of(&error);
        if stays || matches!(daemon, Address::Local(_)) {
            return Err(error);
        }
        // `wait` can say the same about its own connection.
        rest(format!("could not interrupt yet: {error:#}"), &mut said);
    }
}

/// How the user calls nook with `arguments` for the same daemon.
pub fn command_for(daemon: &Address, arguments: &str) -> String {
    match daemon {
        Address::Local(_) => format!("nook {arguments}"),
        Address::Ssh(host) => host.command(arguments),
    }
}

/// `text`, which Nook wrote, with each command that it names in backticks as [`command_for`]
/// gives it.
pub fn commands_in(daemon: &Address, text: &str) -> String {
    match daemon {
        Address::Local(_) => text.to_owned(),
        Address::Ssh(host) => host.commands_in(text),
    }
}

/// Joins the standard input and output to the socket of the daemon, for the `ssh` that a nook
/// on another machine has started. It never starts a daemon, and says by the exit code that
/// none runs.
///
/// The end of the input is the end of the other nook, or it has stopped a trial and reads on.
/// So the daemon can still answer for as long as `linger`. Without a limit, a request that is
/// answered hours later would keep the login open.
pub fn bridge(linger: Duration) -> anyhow::Result<ExitCode> {
    let socket = NookDir::from_home()?.socket();
    let daemon = match UnixStream::connect(&socket) {
        Ok(daemon) => daemon,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(ExitCode::from(EXIT_NO_DAEMON));
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("could not connect to {}", socket.display()));
        }
    };
    // `Stdin` and `Stdout` have buffers that would hold back a part of a line.
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let mut to_daemon = daemon.try_clone()?;
    thread::spawn(move || {
        // The end of either side ends the bridge. The daemon may still have an answer.
        let _ = pass_on(&mut input, &mut to_daemon);
        let _ = to_daemon.shutdown(Shutdown::Write);
        thread::sleep(linger);
        std::process::exit(0);
    });
    let _ = pass_on(&mut &daemon, &mut output);
    Ok(ExitCode::SUCCESS)
}

/// Writes each piece that comes from `from` to `to` at once, until the end of either.
///
/// Not `io::copy`, which uses `splice` on Linux between a socket and a pipe. That waits for the
/// next bytes of the socket while it holds the lock of the pipe, so `sshd` could not read the
/// answer that is in the pipe already until the bridge ends.
fn pass_on(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = [0; 16_384];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => to.write_all(&buffer[..read])?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
