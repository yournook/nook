use std::path::PathBuf;

use crate::task::{TaskId, TaskState};

/// An error about the files that nook keeps in the log directory of a task.
#[derive(Debug, thiserror::Error)]
pub enum TaskLogError {
    /// The logs of a task that is not closed were to be deleted.
    #[error("task {id} is {state}; only the logs of a cleaned or dropped task can be deleted")]
    NotClosed { id: TaskId, state: TaskState },
    /// A log file or directory of a task could not be created.
    #[error("could not open the task log {}", path.display())]
    OpenTaskLog {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The directory for the files that a check writes could not be created.
    #[error("could not create the empty directory {} for a check", path.display())]
    CheckDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The file with the diff of a task could not be written.
    #[error("could not write the diff {}", path.display())]
    WriteTaskDiff {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The log of a job on GitHub could not be written.
    #[error("could not write the log {}", path.display())]
    WriteJobLog {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The log directory of a task could not be deleted.
    #[error("could not delete the task logs {}", path.display())]
    DeleteTaskLogs {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}
