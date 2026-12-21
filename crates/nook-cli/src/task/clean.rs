//! `nook task clean`: remove the worktree of a finished task.

use std::path::Path;

use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_client::text::one_line;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{CleanTask, Request, Response, TaskCleaned};
use nook_core::status::TaskReport;
use nook_core::task::TaskId;
use nook_core::worktree::{KeptBecause, Outcome};

use crate::current_project;

/// Remove the worktree of a finished task, or cancel a queued task.
///
/// This is for a task that you are done with, for example after you merged its
/// branch. `nook task drop` gives one up, and can be undone.
///
/// A task that is queued for a retry is cancelled, and its worktree is
/// removed as for a finished one.
///
/// The branch is deleted only if it is merged into the base branch. A
/// worktree with uncommitted changes is not removed, and a task that is
/// active or being pushed cannot be cleaned. The logs of the task are kept until
/// `nook task delete-logs` deletes them.
#[derive(Debug, Args)]
pub struct CleanArgs {
    /// The ID of the task to clean.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
}

/// Cleans the task `id` of the project of the current directory and prints
/// what that did.
pub fn clean(CleanArgs { task_id: id }: CleanArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    match connection.request(&Request::CleanTask(CleanTask { project, task: id }))? {
        Response::TaskCleaned(TaskCleaned {
            task,
            worktree,
            outcome,
        }) => print!("{}", summary(&task, &worktree, &outcome)),
        other => return Err(client::unexpected(other)),
    }
    Ok(())
}

fn summary(task: &TaskReport, worktree: &Path, outcome: &Outcome) -> String {
    let id = task.id;
    let branch = one_line(&task.branch);
    let worktree = one_line(&worktree.to_string_lossy());
    match outcome {
        Outcome::Cancelled => format!("cancelled task {id}, which was queued\n"),
        Outcome::BranchDeleted => format!(
            "cleaned task {id}\n\
             removed the worktree {worktree}\n\
             deleted the branch {branch}, which was merged\n"
        ),
        Outcome::BranchKept(KeptBecause::Unmerged { base }) => format!(
            "cleaned task {id}\n\
             removed the worktree {worktree}\n\
             kept the branch {branch}, which has commits not merged into {}\n",
            one_line(base)
        ),
        Outcome::BranchKept(KeptBecause::WorktreeNotFound) => format!(
            "cleaned task {id}\n\
             found no worktree of the task at {worktree}\n\
             kept the branch {branch}, which may not be the task's own\n"
        ),
        Outcome::NothingFound => {
            format!("cleaned task {id}\nfound no worktree or branch to remove\n")
        }
    }
}
