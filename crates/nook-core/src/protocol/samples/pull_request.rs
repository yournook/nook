//! The examples of the messages of `pull_request`.

use crate::protocol::samples::Samples;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::pull_request::event::samples::sample_pull_request;
use crate::pull_request::protocol::{
    ClosePullRequest, MergePullRequest, OpenPullRequest, OpenedPullRequest, PlanMerge,
    PlanPullRequest,
};
use crate::pull_request::{
    MergeMethod, MergePlan, MergeTarget, Plan, Review, ReviewVerdict, Target, event,
};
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
