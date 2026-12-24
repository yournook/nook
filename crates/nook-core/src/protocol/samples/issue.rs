//! The examples of the messages of `issue`.

use crate::dependency::{Blocker, BlockerStatus};
use crate::issue::agreement::{Agreement, AgreementPlan};
use crate::issue::known::IssueRef;
use crate::issue::plan::PlannedIssue;
use crate::issue::{Issue, NamedIssue, OpenIssue, OpenIssues, event};
use crate::protocol::samples::Samples;
use crate::protocol::samples::status::{sample_sync, sample_task};
use crate::protocol::{Request, Response};

pub(crate) fn sample_issue() -> Issue {
    Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: "Fix it".to_owned(),
        body: "Now.".to_owned(),
    }
}

fn sample_open_issues() -> OpenIssues {
    OpenIssues {
        issues: vec![OpenIssue {
            issue: sample_issue(),
            labels: vec!["bug".to_owned()],
        }],
        has_more: true,
    }
}

fn sample_plan() -> PlannedIssue {
    PlannedIssue {
        issue: sample_issue(),
        author: "mika".to_owned(),
        is_by_member: true,
        blocked_by: vec![Blocker {
            issue: IssueRef {
                repository: Some("yournook/site".to_owned()),
                number: 7,
            },
            status: BlockerStatus::Open,
        }],
    }
}

pub(crate) fn all() -> Samples {
    let mut responses = vec![
        Response::OpenIssues(sample_open_issues()),
        Response::Issue(NamedIssue {
            issue: sample_issue(),
            is_closed: true,
        }),
        Response::IssuesSynced {
            issues: sample_sync(),
            tasks: vec![sample_task()],
        },
        Response::IssueSync {
            issues: Some(sample_sync()),
        },
        Response::IssueSync { issues: None },
        Response::IssuesPlanned {
            issues: vec![sample_plan()],
        },
    ];
    let agreements = [
        Agreement::NotNeeded,
        Agreement::Missing,
        Agreement::Outdated,
        Agreement::Given,
    ];
    responses.extend(agreements.map(|agreement| {
        Response::AgreementPlan(Box::new(AgreementPlan {
            issue: sample_issue(),
            author: "mika".to_owned(),
            agreement,
            agreed_before: (agreement == Agreement::Outdated).then(sample_issue),
        }))
    }));
    responses.push(Response::AgreementRecorded);
    responses.extend(event::samples::all());
    Samples {
        requests: vec![
            Request::ListIssues {
                project: "app".parse().unwrap(),
            },
            Request::ReadIssue {
                project: "app".parse().unwrap(),
                number: 52,
            },
            Request::SyncIssues {
                project: "app".parse().unwrap(),
            },
            Request::PlanIssues {
                project: "app".parse().unwrap(),
                numbers: vec![52, 5],
            },
            Request::PlanAgreement {
                project: "app".parse().unwrap(),
                number: 52,
            },
            Request::AgreeToIssue {
                project: "app".parse().unwrap(),
                issue: sample_issue(),
            },
        ],
        responses,
        ..Samples::default()
    }
}
