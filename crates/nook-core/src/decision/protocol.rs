//! What a client sends to decide about a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Verdict;
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Approves or rejects a task that needs review. It answers
/// [`Response::Task`] with the task as it is then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecideTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// What the person decided.
    pub verdict: Verdict,
}

impl DecideTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .decide(self.project, self.task, self.verdict)
            .await
            .map(Response::from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::DecideTask;
    use crate::event::Verdict;
    use crate::protocol::Request;
    use crate::protocol::samples::Samples;
    use crate::task::TaskId;

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::DecideTask(DecideTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    verdict: Verdict::Approved { reason: None },
                }),
                Request::DecideTask(DecideTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    verdict: Verdict::Approved {
                        reason: Some("the empty change is intended".to_owned()),
                    },
                }),
                Request::DecideTask(DecideTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    verdict: Verdict::Rejected {
                        reason: "the change is wrong".to_owned(),
                    },
                }),
            ],
            ..Samples::default()
        }
    }
}
