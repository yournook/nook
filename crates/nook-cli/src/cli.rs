//! The command line: every command, in the order of the help. The options and the help of
//! a command are in the module that carries it out.

use clap::{Parser, Subcommand};

const WITHOUT_COMMAND: &str = "\
Without a command, nook opens the board, in any directory. It begins with the
project of the current directory, or else with the one whose board was open last.
That needs a terminal for both input and output. Without one, it prints this help.";

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about, after_help = WITHOUT_COMMAND)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

// A variant that holds the options of a command has no documentation here: it would
// replace the help that the type has.

#[derive(Debug, Subcommand)]
pub enum Command {
    Init(crate::init::InitArgs),
    Run(crate::run::RunArgs),
    Status(crate::status::StatusArgs),
    /// Manage the registered projects.
    Project {
        #[command(subcommand)]
        action: ProjectCommand,
    },
    /// Manage the tasks of the current project.
    Task {
        #[command(subcommand)]
        action: TaskCommand,
    },
    /// Manage the nook daemon.
    Daemon {
        #[command(subcommand)]
        action: DaemonCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    Rename(crate::project::rename::RenameArgs),
    Remove(crate::project::remove::RemoveArgs),
    Relocate(crate::project::relocate::RelocateArgs),
}

#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    Attach(crate::task::attach::AttachArgs),
    Log(crate::task::log::LogArgs),
    Message(crate::task::message::MessageArgs),
    Diff(crate::task::diff::DiffArgs),
    Approve(crate::task::decide::ApproveArgs),
    Reject(crate::task::decide::RejectArgs),
    Stop(crate::task::stop::StopArgs),
    Recheck(crate::task::recheck::RecheckArgs),
    Retry(crate::task::retry::RetryArgs),
    Pr(crate::task::pull_request::PrArgs),
    Merge(crate::task::pull_request::MergeArgs),
    ClosePr(crate::task::pull_request::ClosePrArgs),
    Drop(crate::task::drop::DropArgs),
    Clean(crate::task::clean::CleanArgs),
    DeleteLogs(crate::task::delete_logs::DeleteLogsArgs),
}

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    Run(crate::daemon::run::RunArgs),
    Start(crate::daemon::start::StartArgs),
    Stop(crate::daemon::stop::StopArgs),
}
