//! `nook daemon`: manage the nook daemon.

use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::Context;
use nook_client as client;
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
            let mut connection = client::connect(&NookDir::from_home()?)?;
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
            if client::stop_daemon(&NookDir::from_home()?)? {
                println!("stopped the nook daemon");
            } else {
                println!("no nook daemon was running");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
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

/// Sends this process `SIGTERM` once the process that [`STOP_WITH_PID`] names is
/// gone. Does nothing if the variable is not set.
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

/// How often to ask GitHub, if [`FOLLOW_EVERY`] says it.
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
    let nook = NookDir::from_home()?;
    paths::create(&nook).with_context(|| format!("could not create {}", nook.root().display()))?;
    logging::init(LogSink::File(nook.daemon_log()))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let result = runtime.block_on(async {
        let room = std::env::var_os(ROOM_FILE).map(Into::into);
        let mut daemon = Daemon::start(&nook).await?.wait_for_room(room);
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
