//! `nook --host`: work with the daemon of another machine, over SSH.

use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::{Context, bail};
use nook_client::ssh::{EXIT_NO_DAEMON, Failure, Host};
use nook_client::{self as client, Address, Attempt, Connection, Refusal};
use nook_core::paths::NookDir;
use nook_core::protocol::{Request, Response};
use nook_core::status::TaskReport;

use crate::project::ProjectCommand;
use crate::{Command, current_dir};

/// How long to wait before a lost connection is tried again. Each try is a login on the other
/// machine, and some machines lock out who tries too often.
const RETRY: Duration = Duration::from_secs(5);

/// Where the daemon for `command` is. With the name of a `host`, this logs in there, which
/// may ask the user something.
pub fn address(host: Option<&str>, command: Option<&Command>) -> anyhow::Result<Address> {
    let nook = NookDir::from_home()?;
    let Some(name) = host else {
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
            nook.create()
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
                Err(error) => {
                    let why = format!("{error:#}");
                    if why != said {
                        eprintln!("{why}; trying again");
                        said = why;
                    }
                    thread::sleep(RETRY);
                }
                Ok(_) => return Err(lost),
            }
        };
    }
}

/// Sends `interrupt`, which stops the agent of a task. If another machine cannot be reached
/// now, this goes on trying, and [`wait`] says why it cannot.
pub fn interrupt(daemon: &Address, interrupt: &Request) -> anyhow::Result<()> {
    loop {
        let answer = client::connect(daemon).and_then(|mut it| it.request(interrupt));
        match (answer, daemon) {
            (Ok(Response::InterruptRequested), _) => return Ok(()),
            (Ok(other), _) => return Err(client::unexpected(other)),
            (Err(_), Address::Ssh(_)) => thread::sleep(RETRY),
            (Err(error), Address::Local(_)) => return Err(error),
        }
    }
}

/// How the user calls nook with `arguments` for the same daemon.
pub fn command_for(daemon: &Address, arguments: &str) -> String {
    match daemon {
        Address::Local(_) => format!("nook {arguments}"),
        Address::Ssh(host) => format!("nook --host {host} {arguments}"),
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
        let _ = io::copy(&mut input, &mut to_daemon);
        let _ = to_daemon.shutdown(Shutdown::Write);
        thread::sleep(linger);
        std::process::exit(0);
    });
    let _ = io::copy(&mut &daemon, &mut output);
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::thread;

    use nook_client::ssh::Host;
    use nook_client::{Attempt, attempt};
    use nook_core::paths::NookDir;
    use nook_core::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
    use nook_core::task::TaskId;
    use nook_test_support::TempHome;

    use super::{command_for, in_home, wait};

    #[test]
    fn a_command_that_nook_names_is_for_the_same_machine() {
        let nook = NookDir::new("/home/me/.nook");
        let there = Host::new("build", &nook).unwrap().into();
        assert_eq!(command_for(&(&nook).into(), "status"), "nook status");
        assert_eq!(command_for(&there, "status"), "nook --host build status");
    }

    #[test]
    fn a_refusal_of_the_daemon_is_no_lost_connection() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        let listener = UnixListener::bind(nook.socket()).unwrap();
        let answers = [
            Response::Welcome {
                protocol: PROTOCOL_VERSION,
                version: String::new(),
            },
            Response::error(ErrorCode::RequestFailed, "there is no task 1"),
        ];
        let daemon = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut requests = BufReader::new(stream.try_clone().unwrap()).lines();
            for answer in answers {
                requests.next().unwrap().unwrap();
                let line = serde_json::to_string(&answer).unwrap() + "\n";
                stream.write_all(line.as_bytes()).unwrap();
            }
        });
        let Ok(Attempt::Ready(connection)) = attempt(&nook) else {
            panic!("the daemon should answer");
        };
        // The connection goes to the daemon above. `ssh` runs only if it is taken for lost.
        let there = Host::new("nowhere.invalid", &nook).unwrap().into();
        let request = Request::Wait {
            project: "app".parse().unwrap(),
            task: TaskId::new(1).unwrap(),
        };

        let error = wait(&there, connection, &request).unwrap_err();

        assert_eq!(error.to_string(), "there is no task 1");
        daemon.join().unwrap();
    }

    #[test]
    fn a_directory_in_the_home_is_the_same_one_in_the_home_there() {
        let map = |dir: &str, here, there: Option<&str>| {
            let dir = in_home(dir.into(), here, there.map(Path::new));
            dir.into_os_string().into_string().unwrap()
        };
        let here = Some(Path::new("/Users/me"));
        let there = Some("/home/me");
        assert_eq!(map("/Users/me/code/app", here, there), "/home/me/code/app");
        assert_eq!(map("/Users/me", here, there), "/home/me");
        assert_eq!(map("/Users/mean", here, there), "/Users/mean");
        assert_eq!(map("/Users/me/app", None, there), "/Users/me/app");
        assert_eq!(map("/Users/me/app", here, None), "/Users/me/app");
    }
}
