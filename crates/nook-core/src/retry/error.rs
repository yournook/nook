use crate::task::{TaskId, TaskState};

/// An error about a retry of a task.
#[derive(Debug, thiserror::Error)]
pub enum RetryError {
    /// A dropped task was to run again, but the branch with its work is gone.
    #[error("the branch {branch:?} of the dropped task {id} is gone, so the task cannot run again")]
    DroppedBranchGone { id: TaskId, branch: String },
    /// A task whose agent cannot run again was to be retried.
    #[error(
        "task {id} is {state}; only a task that failed, ended in an error, or was dropped can be \
         retried"
    )]
    NotRetryable { id: TaskId, state: TaskState },
}
