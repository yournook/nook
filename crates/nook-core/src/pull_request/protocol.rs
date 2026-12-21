//! What a client sends to open, merge, or close the pull request of a task, and what it
//! gets.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::PullRequest;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
#[cfg(doc)]
use crate::pull_request::MergePlan;
use crate::pull_request::{MergeMethod, MergeTarget, Plan, Target};
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::task::{Task, TaskId};

/// Asks what [`Request::OpenPullRequest`] would do for a task. Asks GitHub and
/// changes nothing. It answers [`Response::PullRequestPlan`], or with what is
/// missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPullRequest {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl PlanPullRequest {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .plan_pull_request(self.project, self.task)
            .await
            .map(Response::from)
    }
}

impl From<Plan> for Response {
    fn from(plan: Plan) -> Self {
        Self::PullRequestPlan(Box::new(plan))
    }
}

/// Pushes the checked commit of a Passed task, and opens a pull request unless
/// the branch has an open one. Sent only after the user has confirmed `target` or
/// asked for the push with a command that prints it, and refused if the push would
/// go elsewhere by now. It answers
/// [`Response::PullRequest`]. After a failure it can be sent again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPullRequest {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The target of the [`Plan`] that the user saw.
    pub target: Target,
    /// The title of a new pull request.
    pub title: String,
    /// Whether a new pull request is a draft.
    pub draft: bool,
}

impl OpenPullRequest {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .open_pull_request(self.project, self.task, self.target, self.title, self.draft)
            .await
            .map(Response::from)
    }
}

/// The answer to [`Request::OpenPullRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedPullRequest {
    /// The task.
    pub task: TaskReport,
    /// The pull request that has its changes now.
    pub pull_request: Box<PullRequest>,
}

impl From<(Task, PullRequest)> for Response {
    fn from((task, pull_request): (Task, PullRequest)) -> Self {
        Self::PullRequest(OpenedPullRequest {
            task: task.into(),
            pull_request: Box::new(pull_request),
        })
    }
}

/// Asks what [`Request::MergePullRequest`] would do for a task. Asks GitHub and
/// changes nothing there. It answers [`Response::MergePlan`], or with why the pull
/// request cannot be merged now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanMerge {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl PlanMerge {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .plan_merge(self.project, self.task)
            .await
            .map(|plan| Response::MergePlan(Box::new(plan)))
    }
}

/// Merges the pull request of a Passed task on GitHub. Sent only after the user has
/// confirmed `target` or asked for the merge with a command that prints it, and
/// refused if something else would be merged by now. It answers [`Response::Task`],
/// with the task closed as merged if GitHub said already that it is. After a failure
/// it can be sent again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergePullRequest {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The target of the [`MergePlan`] that the user saw.
    pub target: MergeTarget,
    /// One of the methods of the [`MergePlan`].
    pub method: MergeMethod,
}

impl MergePullRequest {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .merge_pull_request(self.project, self.task, self.target, self.method)
            .await
            .map(Response::from)
    }
}

/// Closes the pull request of a task on GitHub without a merge. The branch and the
/// task stay. Sent only when the user asks for it, and refused if `number` is not the
/// pull request of the task. It answers [`Response::Task`]. After a failure it can be
/// sent again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosePullRequest {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The number of the pull request that the user saw.
    pub number: u64,
    /// Why, if the user said so. It becomes a comment on the pull request, which stays
    /// open if that cannot be written.
    pub reason: Option<String>,
}

impl ClosePullRequest {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .close_pull_request(self.project, self.task, self.number, self.reason)
            .await
            .map(Response::from)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{
        ClosePullRequest, MergePullRequest, OpenPullRequest, OpenedPullRequest, PlanMerge,
        PlanPullRequest,
    };
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::pull_request::event::samples::sample_pull_request;
    use crate::pull_request::{
        MergeMethod, MergePlan, MergeTarget, Plan, Review, ReviewVerdict, Target, event,
    };
    use crate::status::protocol::samples::sample_task;
    use crate::task::TaskId;

    fn sample_target(pull_request: Option<u64>) -> Target {
        Target {
            repository: "yournook/app".to_owned(),
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
            pull_request,
        }
    }

    fn sample_merge_target() -> MergeTarget {
        MergeTarget {
            repository: "yournook/app".to_owned(),
            number: 40,
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    fn sample_requests() -> Vec<Request> {
        vec![
            Request::PlanPullRequest(PlanPullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            }),
            Request::OpenPullRequest(OpenPullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                target: sample_target(None),
                title: "Fix it".to_owned(),
                draft: true,
            }),
            Request::PlanMerge(PlanMerge {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            }),
            Request::MergePullRequest(MergePullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                target: sample_merge_target(),
                method: MergeMethod::Squash,
            }),
            Request::ClosePullRequest(ClosePullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                number: 40,
                reason: Some("Another way is better".to_owned()),
            }),
        ]
    }

    pub(crate) fn all() -> Samples {
        let mut responses = vec![
            Response::PullRequestPlan(Box::new(Plan {
                target: sample_target(Some(40)),
                branch: "nook/7".to_owned(),
                commits: 3,
                from_base: 1,
                title: "Fix it".to_owned(),
                body: "fix it\n".to_owned(),
            })),
            Response::PullRequest(OpenedPullRequest {
                task: sample_task(),
                pull_request: Box::new(sample_pull_request()),
            }),
            Response::MergePlan(Box::new(MergePlan {
                target: sample_merge_target(),
                title: "Fix it".to_owned(),
                checks: 3,
                reviews: vec![Review {
                    id: "1".to_owned(),
                    author: "mika".to_owned(),
                    verdict: ReviewVerdict::Approved,
                    is_answered: false,
                }],
                methods: vec![MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase],
            })),
        ];
        responses.extend(event::samples::all());
        Samples {
            requests: sample_requests(),
            responses,
            ..Samples::default()
        }
    }
}
