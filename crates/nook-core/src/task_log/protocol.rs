//! What a client sends to delete logs, and what it gets.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Deletes the logs of one closed task, or of all of them. It answers
/// [`Response::LogsDeleted`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteLogs {
    /// The project of the tasks.
    pub project: ProjectName,
    /// The ID of the task, or every closed task of the project if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
}

impl DeleteLogs {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .delete_logs(self.project, self.task)
            .await
            .map(|tasks| Response::LogsDeleted(LogsDeleted { tasks }))
    }
}

/// The answer to [`Request::DeleteLogs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogsDeleted {
    /// The tasks whose logs were deleted, ordered by ID. A task that had no
    /// logs is not among them.
    pub tasks: Vec<TaskId>,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{DeleteLogs, LogsDeleted};
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::DeleteLogs(DeleteLogs {
                    project: "app".parse().unwrap(),
                    task: Some(TaskId::new(7).unwrap()),
                }),
                Request::DeleteLogs(DeleteLogs {
                    project: "app".parse().unwrap(),
                    task: None,
                }),
            ],
            responses: vec![Response::LogsDeleted(LogsDeleted {
                tasks: vec![TaskId::new(7).unwrap()],
            })],
            ..Samples::default()
        }
    }
}
