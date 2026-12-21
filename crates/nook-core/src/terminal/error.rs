use crate::task::{TaskId, TaskState};

/// An error about the session of an interactive agent.
#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    /// What the terminal of an interactive agent shows could not be stored.
    #[error("could not record the session")]
    RecordSession(#[source] std::io::Error),
    /// An interactive agent printed more than Nook stores.
    #[error("the agent printed more than the {} MiB that Nook records of a session", limit / (1024 * 1024))]
    SessionTooLong { limit: u64 },
    /// A client asked for the terminal of an agent that does not run on one.
    #[error("task {id} is not interactive, so there is no session to attach to")]
    NotInteractive { id: TaskId },
    /// A client asked for the terminal of an agent that no longer runs.
    #[error("task {id} is {state}; its session has ended")]
    SessionEnded { id: TaskId, state: TaskState },
    /// A session was to be finished or looked at, but the agent does not run.
    #[error("task {id} is {state}; no session runs")]
    NoSession { id: TaskId, state: TaskState },
}
