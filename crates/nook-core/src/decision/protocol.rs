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

#[cfg(test)]
pub(crate) mod samples {
    use super::{DecideTask, TaskDecided};
    use crate::event::Verdict;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::status::protocol::samples::sample_task;
    use crate::task::TaskId;

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::DecideTask(DecideTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: None,
                    verdict: Verdict::Approved { reason: None },
                }),
                Request::DecideTask(DecideTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: Some(2),
                    verdict: Verdict::Approved {
                        reason: Some("the empty change is intended".to_owned()),
                    },
                }),
                Request::DecideTask(DecideTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    run: Some(1),
                    verdict: Verdict::Rejected {
                        reason: "the change is wrong".to_owned(),
                    },
                }),
            ],
            responses: vec![Response::TaskDecided(TaskDecided {
                task: sample_task(),
                is_pushed: true,
            })],
            ..Samples::default()
        }
    }
}
