//! What a client sends to see the tasks of a project, and what it gets.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::task::TaskId;

/// Lists the tasks of a project. It answers [`Response::Tasks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListTasks {
    /// The project of the tasks.
    pub project: ProjectName,
}

impl ListTasks {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .tasks(&self.project)
            .await
            .map(|tasks| Response::Tasks(Tasks { tasks }))
    }
}

/// The answer to [`Request::ListTasks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tasks {
    /// Every task of the project, ordered by ID.
    pub tasks: Vec<TaskReport>,
}

/// Asks for the results of a task. It answers [`Response::TaskDetails`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl ShowTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .task_details(&self.project, self.task)
            .await
            .map(|details| Response::TaskDetails(Box::new(details)))
    }
}
