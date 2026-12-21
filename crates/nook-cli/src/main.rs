//! Command-line interface for nook.

mod board;
mod cli;
mod daemon;
mod init;
mod project;
mod run;
mod session;
mod status;
mod task;
mod terminal;

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use anyhow::Context;
use clap::{CommandFactory, Parser};
use nook_client::EXIT_ALREADY_RUNNING;
use nook_client::text::lines;
use nook_core::Error;
use nook_core::daemon::DaemonError;
use nook_core::project::{Project, Registry};

use crate::cli::{Cli, Command, DaemonCommand, ProjectCommand, TaskCommand};

fn main() -> ExitCode {
    let error = match run() {
        Ok(code) => return code,
        Err(error) => error,
    };
    // The standard error of a daemon that runs in the background may be
    // closed, and `eprintln!` would panic on that.
    let _ = writeln!(io::stderr(), "Error: {}", lines(&format!("{error:?}")));
    match error.downcast_ref::<Error>() {
        Some(Error::Daemon(DaemonError::DaemonAlreadyRunning { .. })) => {
            ExitCode::from(EXIT_ALREADY_RUNNING)
        }
        _ => ExitCode::FAILURE,
    }
}

fn run() -> anyhow::Result<ExitCode> {
    match Cli::parse().command {
        None => return open_board_or_help(),
        Some(Command::Init(args)) => init::init(args)?,
        Some(Command::Run(args)) => return run::run(args),
        Some(Command::Status(args)) => status::status(args)?,
        Some(Command::Project { action }) => run_project_command(action)?,
        Some(Command::Task { action }) => run_task_command(action)?,
        Some(Command::Daemon { action }) => run_daemon_command(action)?,
    }
    Ok(ExitCode::SUCCESS)
}

fn run_project_command(action: ProjectCommand) -> anyhow::Result<()> {
    match action {
        ProjectCommand::Rename(args) => project::rename::rename(args),
        ProjectCommand::Remove(args) => project::remove::remove(args),
        ProjectCommand::Relocate(args) => project::relocate::relocate(args),
    }
}

fn run_task_command(action: TaskCommand) -> anyhow::Result<()> {
    match action {
        TaskCommand::Attach(args) => task::attach::attach(args),
        TaskCommand::Log(args) => task::log::log(args),
        TaskCommand::Message(args) => task::message::message(args),
        TaskCommand::Diff(args) => task::diff::diff(args),
        TaskCommand::Approve(args) => task::decide::approve(args),
        TaskCommand::Reject(args) => task::decide::reject(args),
        TaskCommand::Stop(args) => task::stop::stop(args),
        TaskCommand::Recheck(args) => task::recheck::recheck(args),
        TaskCommand::Retry(args) => task::retry::retry(args),
        TaskCommand::Pr(args) => task::pull_request::open_pull_request(args),
        TaskCommand::Merge(args) => task::pull_request::merge(args),
        TaskCommand::ClosePr(args) => task::pull_request::close_pull_request(args),
        TaskCommand::Drop(args) => task::drop::drop_task(args),
        TaskCommand::Clean(args) => task::clean::clean(args),
        TaskCommand::DeleteLogs(args) => task::delete_logs::delete_logs(args),
    }
}

fn run_daemon_command(action: DaemonCommand) -> anyhow::Result<()> {
    match action {
        DaemonCommand::Run(args) => daemon::run::run_daemon(args),
        DaemonCommand::Start(_) => daemon::start::start_daemon(),
        DaemonCommand::Stop(_) => daemon::stop::stop_daemon(),
    }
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

/// The project of the current directory.
fn current_project(registry: &Registry) -> anyhow::Result<Project> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    Ok(registry.resolve(&dir)?)
}
