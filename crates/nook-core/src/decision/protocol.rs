//! What a client sends to decide about a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Verdict;
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::task::TaskId;

/// Approves or rejects a task that needs review. It answers
/// [`Response::TaskDecided`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecideTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The run whose results the client showed. The decision is refused if the task ran
    /// again since. `None` if the client showed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u32>,
    /// What the person decided.
    pub verdict: Verdict,
}

/// The answer to [`DecideTask`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDecided {
    /// The task as it is then.
    pub task: TaskReport,
    /// Whether Nook now pushes the task to a pull request without being asked.
    pub is_pushed: bool,
}

impl DecideTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .decide(self.project, self.task, self.run, self.verdict)
            .await
            .map(Response::TaskDecided)
    }
}
