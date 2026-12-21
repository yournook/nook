use crate::task::{TaskId, TaskState};

/// An error about stopping a task.
#[derive(Debug, thiserror::Error)]
pub enum SchedulerError {
    /// A task that is not active was to be stopped.
    #[error("task {id} is {state}; {}", describe_not_stoppable(*.id, *.state))]
    NotStoppable { id: TaskId, state: TaskState },
}

fn describe_not_stoppable(id: TaskId, state: TaskState) -> String {
    if state == TaskState::Queued {
        format!("it has not started, so cancel it with `nook task drop {id}`")
    } else {
        "only a preparing, running, or verifying task can be stopped".to_owned()
    }
}
