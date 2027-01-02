use crate::event::Origin;
use crate::protocol::samples::Samples;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::pull_request::event::samples::sample_pull_request;
use crate::pull_request::{
    MergeMethod, MergePlan, MergeTarget, Plan, Review, ReviewVerdict, Target, event,
};
use crate::task::TaskId;

fn sample_target(pull_request: Option<u64>) -> Target {
    Target {
        repository: "yournook/app".to_owned(),
        base: "main".to_owned(),
        commit: "c0ffee".to_owned(),
        early: { pull_request.is_none() }.then(|| "it waits for the merge of task 5".to_owned()),
        pull_request,
    }
}

fn sample_merge_target() -> MergeTarget {
    MergeTarget {
        repository: "yournook/app".to_owned(),
        number: 40,
        base: "main".to_owned(),
        commit: "c0ffee".to_owned(),
        into_queue: false,
    }
}

fn sample_requests() -> Vec<Request> {
    vec![
        Request::PlanPullRequest {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        },
        Request::OpenPullRequest {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            target: sample_target(None),
            title: "Fix it".to_owned(),
            draft: true,
        },
        Request::PlanMerge {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        },
        Request::MergePullRequest {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            target: sample_merge_target(),
            method: Some(MergeMethod::Squash),
        },
        Request::HoldMerge {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            run: None,
            held: true,
            shown: None,
        },
        Request::HoldMerge {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            run: None,
            held: false,
            shown: Some(vec![Origin::Lead]),
        },
        Request::ClosePullRequest {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            run: None,
            number: 40,
            reason: Some("Another way is better".to_owned()),
        },
    ]
}

pub fn all() -> Samples {
    let mut responses = vec![
        Response::PullRequestPlan(Box::new(Plan {
            target: sample_target(Some(40)),
            branch: "nook/7".to_owned(),
            commits: 3,
            from_base: 1,
            title: "Fix it".to_owned(),
            body: "fix it\n".to_owned(),
        })),
        Response::PullRequest {
            task: Box::new(sample_task()),
            pull_request: Box::new(sample_pull_request()),
        },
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
