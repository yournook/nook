use crate::task::{TaskId, TaskState};

/// An error about the decision of the user on a task.
#[derive(Debug, thiserror::Error)]
pub enum DecisionError {
    /// A task that does not need review was to be approved or rejected.
    #[error("task {id} is {state}; only a task that needs review can be approved or rejected")]
    NotInReview { id: TaskId, state: TaskState },
}
