//! What a client sends to run the agent of a task again.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Runs the agent of a task that failed, ended in an error, or was dropped
/// again, in the worktree of the task, and returns at once. It answers [`Response::Task`]
/// with the task as it is then, which is Preparing or Queued. It is refused,
/// and changes nothing, if the task cannot be retried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// What the user adds. The agent gets it after everything that they asked for
    /// before. If missing, it gets only what they wrote when they created the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The name of the agent, or the agent of the last run if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl RetryTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .retry(self.project, self.task, self.prompt, self.agent)
            .await
            .map(Response::from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::RetryTask;
    use crate::protocol::Request;
    use crate::protocol::samples::Samples;
    use crate::task::TaskId;

    fn sample_retry(prompt: Option<&str>, agent: Option<&str>) -> Request {
        Request::RetryTask(RetryTask {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            prompt: prompt.map(str::to_owned),
            agent: agent.map(str::to_owned),
        })
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                sample_retry(None, None),
                sample_retry(Some("fix the lint"), Some("plain")),
            ],
            ..Samples::default()
        }
    }
}
