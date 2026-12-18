//! Command-line interface for nook.

mod client;

use std::io::{self, Write};
use std::process::ExitCode;

use anyhow::Context;
use clap::{Parser, Subcommand};
use nook_core::Error;
use nook_core::config;
use nook_core::daemon::Daemon;
use nook_core::logging::{self, LogSink};
use nook_core::paths::NookDir;
use nook_core::project::{self, ProjectName};
use nook_core::protocol::{Request, Response};

/// The exit code of `nook daemon run` when another daemon holds the lock.
const EXIT_ALREADY_RUNNING: u8 = 3;

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Register the current repository as a project.
    ///
    /// Creates a template nook.toml at the root of the working tree if there
    /// is none. An existing one is never changed.
    Init {
        /// The name of the project: lowercase letters, digits, '-', '_' and '.'.
        project_name: ProjectName,
    },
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
    /// Only one daemon runs per data directory. Commands that need the daemon
    /// start it in the background when none runs.
    ///
    /// Exits with code 3 when another daemon already runs.
    Run,
    /// Make sure a daemon of this version runs, and start one if none does.
    Start,
}

fn main() -> ExitCode {
    let Err(error) = run() else {
        return ExitCode::SUCCESS;
    };
    // The standard error of a daemon that runs in the background may be
    // closed, and `eprintln!` would panic on that.
    let _ = writeln!(io::stderr(), "Error: {error:?}");
    match error.downcast_ref::<Error>() {
        Some(Error::DaemonAlreadyRunning { .. }) => ExitCode::from(EXIT_ALREADY_RUNNING),
        _ => ExitCode::FAILURE,
    }
}

fn run() -> anyhow::Result<()> {
    match Cli::parse().command {
        None => Ok(logging::init(LogSink::Stderr)?),
        Some(Command::Init { project_name }) => init(&project_name),
        Some(Command::Daemon {
            action: DaemonCommand::Run,
        }) => run_daemon(),
        Some(Command::Daemon {
            action: DaemonCommand::Start,
        }) => start_daemon(),
    }
}

/// Registers the current repository and creates its `nook.toml` if missing.
///
/// Running it again with the same name succeeds, so that a run that stopped
/// between the two steps can be completed.
fn init(name: &ProjectName) -> anyhow::Result<()> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let root = project::worktree_root(&dir)?;
    match project::register(&NookDir::from_home()?, name.clone(), &dir) {
        Ok(project) => println!(
            "registered {} as the project \"{}\"",
            project.git_dir.display(),
            project.name
        ),
        Err(Error::RepositoryAlreadyRegistered {
            repository,
            name: existing,
        }) if existing == *name => println!(
            "{} is already registered as the project \"{name}\"",
            repository.display()
        ),
        Err(error) => return Err(error.into()),
    }
    if config::create_template(&root)? {
        println!(
            "created {}\n\
             Review it, then commit it to the base branch. Nook reads it only from there.",
            root.join("nook.toml").display()
        );
    } else {
        println!("kept the existing {}", root.join("nook.toml").display());
    }
    Ok(())
}

/// Makes sure a daemon of this protocol version runs, and says so.
fn start_daemon() -> anyhow::Result<()> {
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
    Ok(())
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
    let result = runtime.block_on(async { Daemon::start(&nook).await?.run().await });
    // Dropping the runtime would wait for a git command that hangs.
    runtime.shutdown_background();
    Ok(result?)
}
