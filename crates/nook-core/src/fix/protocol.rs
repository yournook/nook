//! What a client sends to have the agent fix what is wrong with a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::fix::Fault;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Asks what [`Request::FixTask`] would do for a task. Asks GitHub about its pull
/// request and starts nothing. It answers [`Response::FixPlan`], or with an error if
/// nothing is wrong that the agent can fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanFix {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl PlanFix {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .plan_fix(self.project, self.task)
            .await
            .map(|plan| Response::FixPlan(Box::new(plan)))
    }
}

/// Runs the agent of a task again to fix what is wrong with it or with its pull
/// request, and returns at once. Sent only after the user has confirmed `faults`, and
/// refused if something else is wrong by now. It answers [`Response::Task`] with the
/// task as it is then, which is Preparing or Queued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// What is wrong, from [`Response::FixPlan`].
    pub faults: Vec<Fault>,
    /// What the agent is told: the text of the plan, or what the user made of it.
    pub prompt: String,
    /// The name of the agent, or the agent of the last run if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

impl FixTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .fix(
                self.project,
                self.task,
                self.faults,
                self.prompt,
                self.agent,
            )
            .await
            .map(Response::from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{FixTask, PlanFix};
    use crate::fix::{Fault, FaultReport, FixPlan};
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;

    /// One of every fault.
    pub(crate) fn sample_faults() -> Vec<Fault> {
        vec![
            Fault::GateNotPassed {
                name: "lint".to_owned(),
            },
            Fault::Conflict {
                base: "main".to_owned(),
            },
            Fault::ChangesRequested {
                by: vec!["mika".to_owned()],
            },
            Fault::CheckFailed {
                name: "test".to_owned(),
            },
            Fault::Closed,
        ]
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::PlanFix(PlanFix {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                }),
                Request::FixTask(FixTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    faults: sample_faults(),
                    prompt: "Fix it.".to_owned(),
                    agent: None,
                }),
            ],
            responses: vec![Response::FixPlan(Box::new(FixPlan {
                faults: vec![FaultReport {
                    fault: Fault::CheckFailed {
                        name: "test".to_owned(),
                    },
                    details: vec!["test a ... FAILED".to_owned()],
                }],
                pull_request: Some(40),
                prompt: "Fix it.".to_owned(),
                ignored_comments: 2,
            }))],
            ..Samples::default()
        }
    }
}
