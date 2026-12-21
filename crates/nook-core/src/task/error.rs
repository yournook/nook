use super::{TaskId, TaskState};

/// An error about a task, or about what is recorded of it.
#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    /// A title for a task is not valid.
    #[error("invalid task title {title:?}: {reason}")]
    InvalidTaskTitle { title: String, reason: &'static str },
    /// No task has the ID.
    #[error("no task {id}")]
    TaskNotFound { id: TaskId },
    /// The task was recorded without a prompt, so its agent cannot run.
    #[error("task {id} has no recorded prompt")]
    PromptMissing { id: TaskId },
    /// An agent that works alone was to get a prompt with nothing in it.
    #[error("the prompt is empty")]
    PromptEmpty,
    /// The task is not in the state the change was made from.
    #[error("task {id} is {actual}, not {expected}")]
    TaskStateMismatch {
        id: TaskId,
        expected: TaskState,
        actual: TaskState,
    },
    /// A task that needs review has no commit that a decision could be about.
    #[error("task {id} has no recorded commit")]
    CommitMissing { id: TaskId },
}
