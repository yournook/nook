//! Command-line interface for nook.

use anyhow::Context;
use clap::{Parser, Subcommand};
use nook_core::daemon::Daemon;
use nook_core::logging::{self, LogSink};
use nook_core::paths::NookDir;

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Manage the nook daemon.
    Daemon {
        #[command(subcommand)]
        action: DaemonCommand,
    },
}

#[derive(Debug, Subcommand)]
enum DaemonCommand {
    /// Run the daemon in the foreground until it receives SIGTERM or SIGINT.
    ///
    /// Only one daemon runs per data directory. A later change will start the
    /// daemon in the background.
    Run,
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        None => Ok(logging::init(LogSink::Stderr)?),
        Some(Command::Daemon {
            action: DaemonCommand::Run,
        }) => run_daemon(),
    }
}

/// Runs the daemon in the foreground, logging to `daemon.log` in the data
/// directory.
fn run_daemon() -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    nook.create()
        .with_context(|| format!("could not create {}", nook.root().display()))?;
    logging::init(LogSink::File(nook.daemon_log()))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    runtime.block_on(async { Daemon::start(&nook)?.run().await })?;
    Ok(())
}
