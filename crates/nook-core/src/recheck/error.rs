use std::num::NonZeroUsize;

use crate::task::{TaskId, TaskState};

/// An error about a recheck of a task.
#[derive(Debug, thiserror::Error)]
pub enum RecheckError {
    /// A task that cannot be checked again was to be rechecked.
    #[error(
        "task {id} is {state}; only a task that needs review, failed, or ended in an error can be \
         rechecked"
    )]
    NotRecheckable { id: TaskId, state: TaskState },
    /// A person rejected the task, so it is not checked again.
    #[error("task {id} was rejected by the user, so it is not rechecked")]
    RejectedTask { id: TaskId },
    /// A recheck was to give a gate more time that it cannot have.
    #[error("the gate {gate:?} of task {id} gets no more time: {why}")]
    NoMoreTime {
        id: TaskId,
        gate: String,
        /// Why not, such as `it did not run out of time in the last run`.
        why: String,
    },
    /// Every slot of the project is taken, so a task was not rechecked.
    #[error(
        "all {limit} slots of the project are in use, so the task was not rechecked; try again \
         when a task has ended"
    )]
    NoFreeSlot { limit: NonZeroUsize },
}
