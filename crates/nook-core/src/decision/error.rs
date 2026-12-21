use crate::task::{TaskId, TaskState};

/// An error about the decision of the user on a task.
#[derive(Debug, thiserror::Error)]
pub enum DecisionError {
    /// A task that does not need review was to be approved or rejected.
    #[error("task {id} is {state}; only a task that needs review can be approved or rejected")]
    NotInReview { id: TaskId, state: TaskState },
    /// The task ran again after the person had seen the run that they decide about.
    #[error(
        "task {id} ran again since you looked at it, so nothing was decided about run {shown}; \
         look at the results of run {last} and decide again"
    )]
    RanAgain { id: TaskId, shown: u32, last: u32 },
}
