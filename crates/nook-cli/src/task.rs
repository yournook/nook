//! `nook task`: manage the tasks of a project.

use std::path::Path;

use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{Request, Response};
use nook_core::status::TaskReport;
use nook_core::task::TaskId;
use nook_core::worktree::{KeptBecause, Outcome};

use crate::{client, current_project};

/// Cleans the task `id` of the project of the current directory and prints
/// what that did.
pub fn clean(id: TaskId) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    match connection.request(&Request::CleanTask { project, task: id })? {
        Response::TaskCleaned {
            task,
            worktree,
            outcome,
        } => print!("{}", summary(&task, &worktree, &outcome)),
        other => return Err(client::unexpected(other)),
    }
    Ok(())
}

/// Deletes the logs of the Cleaned task `id` of the project of the current
/// directory, or of every Cleaned task if `id` is `None`, and prints which.
pub fn delete_logs(id: Option<TaskId>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let deleted = match connection.request(&Request::DeleteLogs { project, task: id })? {
        Response::LogsDeleted { tasks } => tasks,
        other => return Err(client::unexpected(other)),
    };
    match id {
        Some(id) if deleted.is_empty() => println!("task {id} has no logs"),
        None if deleted.is_empty() => println!("no cleaned task has logs"),
        _ => {
            for id in deleted {
                println!("deleted the logs of task {id}");
            }
        }
    }
    Ok(())
}

fn summary(task: &TaskReport, worktree: &Path, outcome: &Outcome) -> String {
    let TaskReport { id, branch, .. } = task;
    let worktree = worktree.display();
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
             kept the branch {branch}, which has commits not merged into {base}\n"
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
