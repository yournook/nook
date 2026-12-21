//! What a client sends to follow a project, and what it gets.

use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::error::describe;
use crate::project::ProjectName;
use crate::protocol::{ErrorCode, Reply, Response};
use crate::scheduler::Scheduler;
use crate::subscription::TaskOverview;
use crate::task::TaskId;

/// Follows the events of a project and takes over the connection. It
/// answers with the messages described in the documentation of
/// [`crate::protocol`], or with an error if it is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscribe {
    /// The project to follow.
    pub project: ProjectName,
    /// The sequence number of the last event the client has. The first
    /// message is then the next event, and there is no snapshot. Without
    /// it, the first message is the snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
}

impl Subscribe {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Reply {
        match scheduler.subscribe(self.project, self.after).await {
            Ok(subscription) => Reply::Subscription(subscription),
            Err(error) => Reply::One(Response::error(ErrorCode::RequestFailed, describe(&error))),
        }
    }
}

/// The first message of a subscription that starts without `after`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The sequence number of the last event the tasks are derived from,
    /// or 0 if there is none. The events that follow come after it.
    pub seq: u64,
    /// Every task of the project, ordered by ID.
    pub tasks: Vec<TaskOverview>,
}

/// What the agent or the check of a task does now, in a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskActivity {
    /// The task.
    pub task: TaskId,
    /// What it does.
    pub activity: Activity,
}

#[cfg(test)]
pub(crate) mod samples {
    use std::num::NonZeroUsize;
    use std::time::{Duration, UNIX_EPOCH};

    use super::{Snapshot, Subscribe, TaskActivity};
    use crate::activity::Activity;
    use crate::check::event::samples::sample_waiting;
    use crate::event::CheckStarted;
    use crate::issue::protocol::samples::sample_issue;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::pull_request::event::samples::{
        sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
    };
    use crate::status::TaskReport;
    use crate::status::protocol::samples::sample_task;
    use crate::subscription::{Slots, TaskOverview};
    use crate::task::{TaskId, TaskState};

    fn sample_activity() -> Activity {
        Activity {
            last_output: Some(UNIX_EPOCH + Duration::from_millis(1_700_000_000_789)),
            waits_for_user: true,
        }
    }

    fn sample_overview(running_check: Option<CheckStarted>) -> TaskOverview {
        TaskOverview {
            task: sample_task(),
            prompt: Some("fix \"it\"\nnow".to_owned()),
            interactive: true,
            state_since: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
            runs: 2,
            previous_state: Some(TaskState::Running),
            running_check,
            checks_passed: Some(false),
            commit: Some("c0ffee".to_owned()),
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(sample_status()),
            pull_request_unreachable: Some(sample_unreachable()),
            push_failed: Some(sample_push_failed()),
            issue: Some(sample_issue()),
            note: Some("the docs".to_owned()),
        }
    }

    fn sample_responses() -> Vec<Response> {
        vec![
            Response::Snapshot(Snapshot {
                seq: 41,
                tasks: vec![
                    TaskOverview {
                        task: TaskReport {
                            state: TaskState::Verifying,
                            reason: "the agent exited".to_owned(),
                            ..sample_task()
                        },
                        ..sample_overview(Some(CheckStarted {
                            name: "test".to_owned(),
                            number: 2,
                            total: 3,
                        }))
                    },
                    TaskOverview {
                        task: TaskReport {
                            state: TaskState::Verifying,
                            reason: "the agent exited".to_owned(),
                            waiting_check: Some(Box::new(sample_waiting(Some("web")))),
                            activity: Some(Activity {
                                last_output: None,
                                waits_for_user: false,
                            }),
                            ..sample_task()
                        },
                        prompt: None,
                        ..sample_overview(None)
                    },
                ],
            }),
            Response::Snapshot(Snapshot {
                seq: 0,
                tasks: Vec::new(),
            }),
            Response::Slots(Slots {
                max_parallel: NonZeroUsize::new(3),
                used: 1,
            }),
            Response::Slots(Slots {
                max_parallel: None,
                used: 0,
            }),
            Response::Activity(TaskActivity {
                task: TaskId::new(7).unwrap(),
                activity: sample_activity(),
            }),
        ]
    }

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![
                Request::Subscribe(Subscribe {
                    project: "app".parse().unwrap(),
                    after: None,
                }),
                Request::Subscribe(Subscribe {
                    project: "app".parse().unwrap(),
                    after: Some(41),
                }),
            ],
            responses: sample_responses(),
            ..Samples::default()
        }
    }
}
