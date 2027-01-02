mod account;
mod board;
mod daemon;
mod group;
mod hook;
mod host;
mod init;
mod issue;
mod lead;
mod project;
mod run;
mod session;
mod shell;
mod status;
mod task;
mod terminal;
mod ui;
mod update;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, ensure};
use clap::{CommandFactory, Parser, Subcommand};
use nook_client::text::lines;
use nook_client::{Address, Connection, EXIT_ALREADY_RUNNING};
use nook_core::Error;
use nook_core::records::status::TaskDetails;
use nook_core::records::task::TaskId;
use nook_core::repository::project::{Project, ProjectName};
use nook_core::service::protocol::{ListedProject, ProjectKey};
use nook_core::system::launch::wait;

/// With the commit if this is no release, see `build.rs`.
const SAYS_VERSION: &str = env!("NOOK_SAYS_VERSION");

const WITHOUT_COMMAND: &str = "\
Without a command, nook opens the board, in any directory. It begins with the
project of the current directory, or else with the one whose board was open last.
That needs a terminal for both input and output. Without one, it prints this help.";

#[derive(Debug, Parser)]
#[command(name = "nook", version = SAYS_VERSION, about, after_help = WITHOUT_COMMAND)]
struct Cli {
    /// Work with the daemon of another machine over SSH, such as `nook --host build-server`.
    /// NAME is what you give to `ssh`. The agents, the worktrees, and the checks are there.
    #[arg(long, value_name = "NAME")]
    host: Option<String>,
    /// What an update had on the screen before it. Each later nook has to take it, because the one
    /// before starts it.
    #[arg(long, value_name = "PLACE", hide = true)]
    open_at: Option<String>,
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
    /// Put projects together in groups.
    Group {
        #[command(subcommand)]
        action: group::GroupCommand,
    },
    Lead(lead::LeadArgs),
    Terminal(shell::TerminalArgs),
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
    /// Manage the accounts with which the agents work.
    Account {
        #[command(subcommand)]
        action: account::AccountCommand,
    },
    Ui(ui::UiArgs),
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
    daemon: Address,
    project: Project,
    label: String,
    connection: Connection,
}

impl Here {
    /// Connects to `daemon`, which is started if none runs, and asks it for the project of
    /// the current directory.
    fn open(daemon: &Address) -> anyhow::Result<Self> {
        let mut connection = host::connect(daemon)?;
        let dir = host::dir_there(daemon, &mut connection)?;
        let ListedProject { project, label } = connection.find_project(ProjectKey::Dir(dir))?;
        Ok(Self {
            daemon: daemon.clone(),
            project,
            label,
            connection,
        })
    }

    fn name(&self) -> ProjectName {
        self.project.name.clone()
    }

    fn details(&mut self, id: TaskId) -> anyhow::Result<TaskDetails> {
        self.connection.task_details(self.name(), id)
    }

    /// The details without what is in the worktree now, which takes longer.
    fn recorded(&mut self, id: TaskId) -> anyhow::Result<TaskDetails> {
        self.connection.recorded_details(self.name(), id)
    }
}

fn main() -> ExitCode {
    // Not a command of the enum above, because what follows is the command of a step as it is, and
    // it should start as if this were not here.
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|first| first == wait::NAME) {
        return wait::run(args);
    }
    let Cli {
        host,
        open_at,
        command,
    } = Cli::parse();
    // The others run in the background, or are about the version already.
    let is_for_tasks = !matches!(
        command,
        Some(Command::Daemon { .. } | Command::Itself { .. } | Command::Hook(_))
    );
    let code =
        run(host.as_deref(), open_at.as_deref(), command).unwrap_or_else(|error| report(&error));
    if is_for_tasks {
        update::notice::show();
    }
    code
}

fn report(error: &anyhow::Error) -> ExitCode {
    // The standard error of a daemon that runs in the background may be
    // closed, and `eprintln!` would panic on that.
    let _ = writeln!(io::stderr(), "Error: {}", lines(&format!("{error:?}")));
    match error.downcast_ref::<Error>() {
        Some(Error::DaemonAlreadyRunning { .. }) => ExitCode::from(EXIT_ALREADY_RUNNING),
        _ => ExitCode::FAILURE,
    }
}

fn run(
    host: Option<&str>,
    open_at: Option<&str>,
    command: Option<Command>,
) -> anyhow::Result<ExitCode> {
    if command.is_none() && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return print_help();
    }
    let daemon = &host::address(host, command.as_ref())?;
    match command {
        None => return board::open(daemon, open_at),
        Some(Command::Ui(args)) => return ui::run(&args),
        Some(Command::Init(args)) => init::init(args)?,
        Some(Command::Run(args)) => return run::run(daemon, args),
        Some(Command::Status(args)) => status::status(daemon, args)?,
        Some(Command::Project { action }) => project::run(daemon, action)?,
        Some(Command::Group { action }) => group::run(daemon, action)?,
        Some(Command::Lead(args)) => lead::run(daemon, &args)?,
        Some(Command::Terminal(args)) => shell::run(daemon, &args)?,
        Some(Command::Task { action }) => task::run(daemon, action)?,
        Some(Command::Issue { action }) => issue::run(daemon, action)?,
        Some(Command::Account { action }) => account::run(daemon, action)?,
        Some(Command::Daemon { action }) => return daemon::run(action),
        Some(Command::Itself { action }) => update::run(action)?,
        Some(Command::Hook(args)) => return hook::run(&args),
    }
    Ok(ExitCode::SUCCESS)
}

/// Prints the help, so a script that runs `nook` gets the commands and no screen.
fn print_help() -> anyhow::Result<ExitCode> {
    let help = Cli::command().render_help();
    match write!(io::stdout(), "{help}") {
        // The reader, such as `head`, has seen enough.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {}
        result => result.context("could not print the help")?,
    }
    Ok(ExitCode::SUCCESS)
}

fn current_dir() -> anyhow::Result<PathBuf> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let shown = dir.display();
    ensure!(
        dir.to_str().is_some(),
        "the path of the current directory is not valid UTF-8: {shown}"
    );
    Ok(dir)
}
