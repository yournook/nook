use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::Context;
use nook_client::at_login::{AtLogin, State};
use nook_client::{self as client, LockHolder, data_dir};
use nook_core::service::daemon::{Daemon, Ended};
use nook_core::service::protocol::{Request, Response};
use nook_core::system::logging::{self, LogSink};
use nook_core::system::paths::{self, NookDir};
use rustix::process::{Pid, Signal, getpid, kill_process, setsid, test_kill_process};

use crate::host;

use clap::Subcommand;

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum DaemonCommand {
    /// Run the daemon in the foreground until it receives SIGTERM or SIGINT.
    ///
    /// Only one daemon runs per data directory. Commands that need the daemon
    /// start it in the background when none runs.
    ///
    /// Exits with code 3 when another daemon already runs.
    Run {
        /// Leave the terminal: move to a session of its own.
        #[arg(long, hide = true)]
        new_session: bool,
    },
    /// Make sure a daemon of this version runs, and start one if none does.
    Start,
    /// Stop the daemon and wait until it has stopped.
    ///
    /// Active tasks are stopped and end in an error. Waiting and queued tasks stay
    /// so, and go on with the next daemon. Also stops a daemon of another version.
    Stop,
    /// Say whether the daemon runs, and whether it starts when you log in.
    Status,
    /// Start the daemon each time that you log in.
    ///
    /// This asks launchd on macOS, and `systemd --user` on Linux. It counts from the next login,
    /// and changes nothing about a daemon that runs. Without it, the first command that needs the
    /// daemon starts one.
    Install,
    /// Do not start the daemon when you log in anymore. One that runs goes on.
    Uninstall,
    /// Join the standard input and output to the socket of the daemon.
    ///
    /// `nook --host` runs this on the other machine. Exits with code 4 when no daemon runs.
    #[command(hide = true)]
    Bridge {
        /// How long the daemon may still answer after the end of the input.
        #[arg(long, default_value_t = 300_000)]
        linger_ms: u64,
    },
}

pub fn run(command: DaemonCommand) -> anyhow::Result<ExitCode> {
    match command {
        DaemonCommand::Run { new_session } => run_daemon(new_session)?,
        DaemonCommand::Bridge { linger_ms } => {
            return host::bridge(Duration::from_millis(linger_ms));
        }
        DaemonCommand::Start => {
            let mut connection = client::connect(&data_dir::own()?)?;
            let response = connection.request(&Request::Ping)?;
            anyhow::ensure!(
                response == Response::Pong,
                "the daemon answered a ping with {response:?}"
            );
            println!(
                "the nook daemon is running (version {}, protocol {})",
                connection.version, connection.protocol
            );
        }
        DaemonCommand::Stop => {
            if client::stop_daemon(&data_dir::own()?)? {
                println!("stopped the nook daemon");
            } else {
                println!("no nook daemon was running");
            }
        }
        DaemonCommand::Status => status(&data_dir::own()?)?,
        DaemonCommand::Install => {
            turn(true)?;
            println!("The nook daemon starts when you log in, from the next time on.");
            if cfg!(target_os = "linux") {
                println!(
                    "When you have logged out everywhere, systemd ends it and its active tasks. \
                     `loginctl enable-linger` lets it go on, and starts it with the machine."
                );
            }
        }
        DaemonCommand::Uninstall => {
            turn(false)?;
            println!("The nook daemon does not start when you log in.");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn turn(on: bool) -> anyhow::Result<()> {
    let at_login = AtLogin::own(&data_dir::own()?);
    let turned = at_login.and_then(|at_login| at_login.turn(on));
    turned.map(drop).map_err(anyhow::Error::msg)
}

/// Changes nothing, also not with the daemon of another version.
fn status(nook: &NookDir) -> anyhow::Result<()> {
    let holder = LockHolder::find(nook)?;
    let is_held = holder != LockHolder::Nobody;
    let daemon = { is_held.then(|| client::probe(nook)) }.transpose()?;
    match (holder, daemon.flatten()) {
        (LockHolder::Nobody, _) => {
            println!("No nook daemon runs. The next command that needs one starts it.");
        }
        (LockHolder::Daemon(Some(pid)), Some(daemon)) => println!(
            "The nook daemon runs (process {pid}, protocol {}), with {} active task(s) or lead(s).",
            daemon.protocol, daemon.active_tasks
        ),
        (LockHolder::Daemon(_), _) => println!("The nook daemon is starting or stopping."),
    }
    let at_login = AtLogin::own(nook).map_err(anyhow::Error::msg)?;
    match at_login.look().map_err(anyhow::Error::msg)? {
        State::On => println!("It starts when you log in."),
        State::Off => {
            println!("It does not start when you log in. `nook daemon install` changes that.");
        }
        State::Other => println!(
            "Another nook starts when you log in, or this one with other data: {}. `nook daemon \
             install` puts this one in its place.",
            at_login.file().display()
        ),
    }
    Ok(())
}

/// Names a process that the daemon does not outlive. Only tests set it, so that a
/// test that is killed leaves no daemon behind.
const STOP_WITH_PID: &str = "NOOK_STOP_WITH_PID";

/// The environment variable with how often the daemon asks GitHub about the pull
/// requests, in milliseconds. Only for tests.
const FOLLOW_EVERY: &str = "NOOK_FOLLOW_EVERY_MS";

/// The environment variable with a file that says how much room there is on the disk and whether
/// memory is short, instead of the machine. Only for tests, which pass on a full machine too.
const ROOM_FILE: &str = "NOOK_ROOM_FILE";

/// How often the daemon checks whether the process of [`STOP_WITH_PID`] is there.
const STOP_WITH_INTERVAL: Duration = Duration::from_millis(500);

/// @109-109c
fn stop_with_test() -> anyhow::Result<()> {
    let Some(value) = std::env::var_os(STOP_WITH_PID) else {
        return Ok(());
    };
    let test = value
        .to_str()
        .and_then(|value| value.parse().ok())
        .and_then(Pid::from_raw)
        .with_context(|| format!("{STOP_WITH_PID} is not a process ID: {}", value.display()))?;
    thread::spawn(move || {
        while test_kill_process(test).is_ok() {
            thread::sleep(STOP_WITH_INTERVAL);
        }
        // A process can always signal itself.
        let _ = kill_process(getpid(), Signal::TERM);
    });
    Ok(())
}

fn follow_interval() -> anyhow::Result<Option<Duration>> {
    let Some(value) = std::env::var_os(FOLLOW_EVERY) else {
        return Ok(None);
    };
    let millis = value.to_str().and_then(|value| value.parse().ok());
    millis
        .map(|millis| Some(Duration::from_millis(millis)))
        .with_context(|| {
            format!(
                "{FOLLOW_EVERY} is not a number of milliseconds: {}",
                value.display()
            )
        })
}

/// Runs the daemon in the foreground, logging to `daemon.log` in the data
/// directory. With `new_session`, it first leaves the terminal it was started
/// from, so that no login shell, agent, or check can read from it. After an update, it
/// starts the next daemon in the background.
fn run_daemon(new_session: bool) -> anyhow::Result<()> {
    if new_session {
        setsid().context("could not start a new session")?;
    }
    stop_with_test()?;
    // Linux does not know the path any more once an update has replaced the file.
    let program = std::env::current_exe().context("could not find the nook executable")?;
    let follow_interval = follow_interval()?;
    let nook = data_dir::own()?;
    paths::create(&nook).with_context(|| format!("could not create {}", nook.root().display()))?;
    logging::init(LogSink::File(nook.daemon_log()))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let result = runtime.block_on(async {
        let room = std::env::var_os(ROOM_FILE).map(Into::into);
        let mut daemon = Daemon::start(&nook).await?.wait_for_room(room);
        // Not before, because each command that waits for the daemon to start may run this, and only
        // one of them gets the lock.
        tracing::info!(version = crate::SAYS_VERSION, "this is the daemon");
        if let Some(interval) = follow_interval {
            daemon = daemon.follow_every(interval);
        }
        daemon.run().await
    });
    // Dropping the runtime would wait for a git command that hangs.
    runtime.shutdown_background();
    if result? == Ended::ToRestart {
        // The lock is free by now.
        client::spawn_daemon(&program)?;
    }
    Ok(())
}
