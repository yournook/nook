use crate::task::{TaskId, TaskState};

/// An error about a conversation with the agent of a task.
#[derive(Debug, thiserror::Error)]
pub enum ConversationError {
    /// A conversation was to start about a task that has not stopped, or is closed.
    #[error("task {id} is {state}; {}", describe_no_conversation(*.state))]
    NoConversation { id: TaskId, state: TaskState },
    /// A conversation was to start about a task whose worktree was never ready.
    #[error(
        "the worktree of task {id} was never ready, so there is nothing to talk about yet; retry \
         the task instead"
    )]
    NeverPrepared { id: TaskId },
}

fn describe_no_conversation(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "its agent has not started yet",
        TaskState::Cleaned | TaskState::Merged => "its worktree is gone",
        TaskState::Dropped => "its worktree is gone, so retry the task instead",
        _ => "a conversation starts only about a task that has stopped",
    }
}
