//! `nook task delete-logs`: delete the logs of closed tasks.

use clap::builder::TypedValueParser;
use clap::{ArgGroup, Args, value_parser};
use nook_client as client;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{DeleteLogs, LogsDeleted, Request, Response};
use nook_core::task::TaskId;

use crate::current_project;

/// Delete the logs of a closed task, or of every closed task.
///
/// A task is closed once its pull request is merged, or it is cleaned or dropped.
///
/// The logs hold the output of setup, the agent, and the checks. What
/// `nook status` shows of the task besides them is kept.
#[derive(Debug, Args)]
#[command(group = ArgGroup::new("target").required(true).args(["task_id", "all"]))]
pub struct DeleteLogsArgs {
    /// The ID of the closed task.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: Option<TaskId>,
    /// Delete the logs of every closed task of the current project.
    #[arg(long)]
    all: bool,
}

/// Deletes the logs of the closed task `id` of the project of the current
/// directory, or of every closed task if `id` is `None`, and prints which.
pub fn delete_logs(
    // The parser makes sure that the ID is missing only with `--all`.
    DeleteLogsArgs {
        task_id: id,
        all: _,
    }: DeleteLogsArgs,
) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let deleted =
        match connection.request(&Request::DeleteLogs(DeleteLogs { project, task: id }))? {
            Response::LogsDeleted(LogsDeleted { tasks }) => tasks,
            other => return Err(client::unexpected(other)),
        };
    match id {
        Some(id) if deleted.is_empty() => println!("task {id} has no logs"),
        None if deleted.is_empty() => println!("no closed task has logs"),
        _ => {
            for id in deleted {
                println!("deleted the logs of task {id}");
            }
        }
    }
    Ok(())
}
