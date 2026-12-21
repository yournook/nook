//! `nook task retry`: run the agent of a task again.

use clap::builder::{NonEmptyStringValueParser, TypedValueParser};
use clap::{Args, value_parser};
use nook_client as client;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{Request, RetryTask};
use nook_core::task::{TaskId, TaskState};

use crate::current_project;

/// Run the agent of a task again, on top of what it already did.
///
/// The agent runs in the same worktree and on the same branch. Earlier
/// commits stay, and so do changes that the agent or you left there: what is
/// not committed is committed after the agent. Then every check runs as for a
/// new task, and the whole change since the task began is judged.
///
/// Nook reads `nook.toml` and `~/.nook/nook.toml` again, except for
/// `[worktree]`, which the worktree was prepared with. If setup or another
/// part of the preparation failed, `[worktree]` is read again too and the
/// preparation runs again.
///
/// Only a task that failed, ended in an error, or was dropped is retried. A
/// dropped one gets a new worktree from its branch, which is prepared like the
/// first one. Reject a task that needs review first. It is refused, and
/// nothing changes, if the branch is gone, if the worktree of a task that was
/// not dropped is gone, or if another branch is checked out in it.
///
/// Returns at once. If no slot is free, the task waits in the queue, and
/// `nook task drop` cancels it. Follow the task with `nook status`. A task
/// that `nook run --interactive` started is interactive again: talk to the
/// agent with `nook task attach`.
#[derive(Debug, Args)]
pub struct RetryArgs {
    /// The ID of the task to run again.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// What to add to what you asked for. The agent gets the first prompt, with the
    /// text of the issue if there is one, then what you added in earlier retries,
    /// and this last [default: only the first prompt again].
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    prompt: Option<String>,
    /// The name of an agent in nook.toml or ~/.nook/nook.toml [default: the
    /// agent of the last run].
    #[arg(long, value_name = "NAME")]
    agent: Option<String>,
}

/// Runs the agent of the task `id` of the project of the current directory again
/// and says whether it started or waits, without waiting for it.
pub fn retry(args: RetryArgs) -> anyhow::Result<()> {
    let RetryArgs {
        task_id: id,
        prompt,
        agent,
    } = args;
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let task = client::connect(&nook)?.request_task(&Request::RetryTask(RetryTask {
        project,
        task: id,
        prompt,
        agent,
    }))?;
    match task.state {
        TaskState::Queued => println!("queued task {id} for a retry"),
        _ => println!("retrying task {id}"),
    }
    Ok(())
}
