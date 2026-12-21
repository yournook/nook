//! What a client sends to run the checks of a task again.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::limit::GateLimit;
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Runs the checks of a task that has ended again, on the commit that was
/// checked, and returns at once. It answers [`Response::Task`] with the task
/// as it is then, which is Verifying. It is refused, and changes nothing, if
/// the task cannot be rechecked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecheckTask {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The new limits of the gates that did not finish in the last run, for this
    /// task only. If there are any, only the checks without a result in that run
    /// run again, and the others keep theirs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_time: Vec<GateLimit>,
}

impl RecheckTask {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .recheck(self.project, self.task, self.more_time)
            .await
            .map(Response::from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::Duration;

    use super::RecheckTask;
    use crate::limit::GateLimit;
    use crate::protocol::Request;
    use crate::protocol::samples::Samples;
    use crate::task::TaskId;

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::RecheckTask(RecheckTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    more_time: Vec::new(),
                }),
                Request::RecheckTask(RecheckTask {
                    project: "app".parse().unwrap(),
                    task: TaskId::new(7).unwrap(),
                    more_time: vec![GateLimit {
                        name: "mutants".to_owned(),
                        timeout: Duration::from_mins(90),
                    }],
                }),
            ],
            ..Samples::default()
        }
    }
}
