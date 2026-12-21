use std::path::PathBuf;

use crate::task::{TaskId, TaskState};

/// An error about creating, cleaning, or dropping the worktree of a task.
#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    /// The task is active or was cleaned before.
    #[error("task {id} is {state}; only a queued, passed, failed, or error task can be cleaned")]
    NotCleanable { id: TaskId, state: TaskState },
    /// The task is active or was closed before.
    #[error(
        "task {id} is {state}; only a task that is queued, needs review, passed, failed, or ended \
         in an error can be dropped"
    )]
    NotDroppable { id: TaskId, state: TaskState },
    /// Files that nook copied into the worktree were edited since. They are not
    /// committed, because they can hold secrets, so removing them would lose that.
    #[error(
        "the worktree {} was not removed, because files that Nook copied into it were edited, and \
         Nook does not commit those; copy what you need and delete them:\n{changes}",
        path.display()
    )]
    CopiesEdited { path: PathBuf, changes: String },
    /// The branch belongs to a task that has not been closed.
    #[error("the branch {branch:?} is already used by task {task}")]
    BranchInUse { branch: String, task: TaskId },
    /// The worktree directory belongs to a task that has not been closed.
    #[error("the worktree {} is already used by task {task}", worktree.display())]
    WorktreeInUse { worktree: PathBuf, task: TaskId },
    /// Something already exists where the task's worktree would be created.
    #[error("{} already exists, so the task was not started", path.display())]
    WorktreeExists { path: PathBuf },
    /// The task's worktree has uncommitted changes, so it was not removed.
    #[error(
        "the worktree {} has uncommitted changes and was not removed:\n{changes}",
        path.display()
    )]
    WorktreeDirty { path: PathBuf, changes: String },
    /// A local branch of the task's name already exists.
    #[error("the branch {branch:?} already exists, so the task was not started")]
    BranchExists { branch: String },
    /// The directory that holds the task's worktree could not be created.
    #[error("could not create {}", path.display())]
    CreateWorktreeDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}
