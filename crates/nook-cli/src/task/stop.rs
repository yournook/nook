//! `nook task stop`: stop an active task.

use anyhow::bail;
use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_client::text::one_line;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{Request, StopTask};
use nook_core::task::{TaskId, TaskState};

use crate::current_project;

/// Stop an active task, so that it ends in an error.
///
/// Stops setup, the agent, or the check that runs, with every process in
/// its process group, and waits until the task has ended. Processes that
/// ignore SIGTERM are killed after 5 seconds. The next queued task then
/// starts.
///
/// The task keeps its worktree and branch, until you drop or clean it. A
/// queued task is cancelled with `nook task drop` instead.
#[derive(Debug, Args)]
pub struct StopArgs {
    /// The ID of the task to stop.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
}

/// Stops the active task `id` of the project of the current directory, waits
/// until it has ended, and prints the recorded reason.
pub fn stop(StopArgs { task_id: id }: StopArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let request = Request::StopTask(StopTask {
        project: project.clone(),
        task: id,
    });
    let task = connection.request_task(&request)?;
    if task.state != TaskState::Error {
        if connection.task_details(project, id)?.back_in_run.is_some() {
            println!(
                "stopped the conversation about task {id}, in which nothing happened. It is {} as before: {}",
                task.state,
                one_line(&task.reason)
            );
            return Ok(());
        }
        bail!(
            "task {id} ended before it could be stopped, and is {}: {}",
            task.state,
            task.reason
        );
    }
    println!("stopped task {id}: {}", one_line(&task.reason));
    Ok(())
}
