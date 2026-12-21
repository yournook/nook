//! `nook task drop`: give up a task.

use std::path::Path;

use clap::builder::{NonEmptyStringValueParser, TypedValueParser};
use clap::{Args, value_parser};
use nook_client as client;
use nook_client::text::one_line;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{DropTask, Request, Response, TaskDropped};
use nook_core::status::TaskReport;
use nook_core::task::TaskId;
use nook_core::worktree::DropOutcome;

use crate::current_project;

/// Give up a task that is queued or has ended.
///
/// Removes the worktree and keeps the branch and the logs. What is not
/// committed in the worktree is committed to the branch first, and the command
/// prints the commit. Ignored files, such as build output, are deleted.
///
/// It is refused, and the worktree stays, if a file that Nook copied into it
/// was edited, because Nook does not commit those, or if another branch is
/// checked out in it. Stop an active task first, and wait for one that is
/// being pushed.
///
/// `nook status --closed` lists the task, and `nook task retry` runs it again
/// from its branch. Use `nook task clean` after you merged the branch.
#[derive(Debug, Args)]
pub struct DropArgs {
    /// The ID of the task to drop.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// Why you drop it.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    note: Option<String>,
}

/// Drops the task `id` of the project of the current directory, with the `note` of
/// the user, and prints what that did.
pub fn drop_task(DropArgs { task_id: id, note }: DropArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let request = Request::DropTask(DropTask {
        project,
        task: id,
        note,
    });
    match connection.request(&request)? {
        Response::TaskDropped(TaskDropped {
            task,
            worktree,
            outcome,
        }) => print!("{}", drop_summary(&task, &worktree, &outcome)),
        other => return Err(client::unexpected(other)),
    }
    Ok(())
}

fn drop_summary(task: &TaskReport, worktree: &Path, outcome: &DropOutcome) -> String {
    let id = task.id;
    let branch = one_line(&task.branch);
    let removed = format!(
        "dropped task {id}\nremoved the worktree {}\n",
        one_line(&worktree.to_string_lossy())
    );
    match outcome {
        DropOutcome::Cancelled => format!("dropped task {id}, which was queued\n"),
        DropOutcome::WorktreeRemoved { saved: None } => {
            format!("{removed}kept the branch {branch}\n")
        }
        DropOutcome::WorktreeRemoved {
            saved: Some(commit),
        } => format!(
            "{removed}kept the branch {branch}, with the uncommitted changes in commit {commit}\n"
        ),
        DropOutcome::NoWorktree => format!("dropped task {id}\nfound no worktree to remove\n"),
    }
}
