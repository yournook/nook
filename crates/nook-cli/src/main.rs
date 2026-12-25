//! Command-line interface for nook.

mod board;
mod daemon;
mod hook;
mod init;
mod issue;
mod project;
mod run;
mod session;
mod status;
mod task;
mod terminal;
mod update;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, ensure};
use clap::{CommandFactory, Parser, Subcommand};
use nook_client::text::lines;
use nook_client::{self as client, Connection, EXIT_ALREADY_RUNNING};
use nook_core::Error;
use nook_core::paths::NookDir;
use nook_core::project::{Project, ProjectName};
use nook_core::protocol::{ListedProject, ProjectKey};
use nook_core::status::TaskDetails;
use nook_core::task::TaskId;

const WITHOUT_COMMAND: &str = "\
Without a command, nook opens the board, in any directory. It begins with the
project of the current directory, or else with the one whose board was open last.
That needs a terminal for both input and output. Without one, it prints this help.";

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about, after_help = WITHOUT_COMMAND)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

// Every command, in the order of the help. A variant that holds the options of a
// command has no documentation here: it would replace the help that the type has.

#[derive(Debug, Subcommand)]
enum Command {
    Init(init::InitArgs),
    Run(run::RunArgs),
    Status(status::StatusArgs),
    /// Manage the registered projects.
    Project {
        #[command(subcommand)]
        action: project::ProjectCommand,
    },
    /// Manage the tasks of the current project.
    Task {
        #[command(subcommand)]
        action: task::TaskCommand,
    },
    /// Make tasks of the issues on GitHub that have the label of the current project.
    Issue {
        #[command(subcommand)]
        action: issue::IssueCommand,
    },
    /// Manage the nook daemon.
    Daemon {
        #[command(subcommand)]
        action: daemon::DaemonCommand,
    },
    /// Update nook, or go back to the version before.
    #[command(name = "self")]
    Itself {
        #[command(subcommand)]
        action: update::SelfCommand,
    },
    #[command(hide = true)]
    Hook(hook::HookArgs),
}

/// What a command about the tasks of the current project works with.
struct Here {
    nook: NookDir,
    /// The project of the current directory.
    project: Project,
    /// What a person reads for the project.
    label: String,
    connection: Connection,
}

impl Here {
    /// Connects to the daemon, which is started if none runs, and asks it for the
    /// project of the current directory.
    fn open() -> anyhow::Result<Self> {
        let nook = NookDir::from_home()?;
        let dir = current_dir()?;
        let mut connection = client::connect(&nook)?;
        let ListedProject { project, label } = connection.find_project(ProjectKey::Dir(dir))?;
        Ok(Self {
            nook,
            project,
            label,
            connection,
        })
    }

    /// The internal name of the project.
    fn name(&self) -> ProjectName {
        self.project.name.clone()
    }

    fn details(&mut self, id: TaskId) -> anyhow::Result<TaskDetails> {
        self.connection.task_details(self.name(), id)
    }
}

fn main() -> ExitCode {
    let command = Cli::parse().command;
    // The others run in the background, or are about the version already.
    let is_for_tasks = !matches!(
        command,
        Some(Command::Daemon { .. } | Command::Itself { .. } | Command::Hook(_))
    );
    let code = run(command).unwrap_or_else(|error| report(&error));
    if is_for_tasks {
        update::notice::show();
    }
    code
}

/// Prints `error`, and returns the exit code for it.
fn report(error: &anyhow::Error) -> ExitCode {
    // The standard error of a daemon that runs in the background may be
    // closed, and `eprintln!` would panic on that.
    let _ = writeln!(io::stderr(), "Error: {}", lines(&format!("{error:?}")));
    match error.downcast_ref::<Error>() {
        Some(Error::DaemonAlreadyRunning { .. }) => ExitCode::from(EXIT_ALREADY_RUNNING),
        _ => ExitCode::FAILURE,
    }
}

fn run(command: Option<Command>) -> anyhow::Result<ExitCode> {
    match command {
        None => return open_board_or_help(),
        Some(Command::Init(args)) => return init::init(args),
        Some(Command::Run(args)) => return run::run(args),
        Some(Command::Status(args)) => status::status(args)?,
        Some(Command::Project { action }) => project::run(action)?,
        Some(Command::Task { action }) => task::run(action)?,
        Some(Command::Issue { action }) => issue::run(action)?,
        Some(Command::Daemon { action }) => daemon::run(action)?,
        Some(Command::Itself { action }) => update::run(action)?,
        Some(Command::Hook(args)) => return hook::run(&args),
    }
    Ok(ExitCode::SUCCESS)
}

/// Opens the board if input and output are a terminal, and prints the help
/// otherwise, so a script that runs `nook` gets the commands and no screen.
fn open_board_or_help() -> anyhow::Result<ExitCode> {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        return board::open();
    }
    let help = Cli::command().render_help();
    match write!(io::stdout(), "{help}") {
        // The reader, such as `head`, has seen enough.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {}
        result => result.context("could not print the help")?,
    }
    Ok(ExitCode::SUCCESS)
}

/// The current directory, as the daemon can be asked about it.
fn current_dir() -> anyhow::Result<PathBuf> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let shown = dir.display();
    ensure!(
        dir.to_str().is_some(),
        "the path of the current directory is not valid UTF-8: {shown}"
    );
    Ok(dir)
}
