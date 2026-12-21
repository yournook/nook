//! The examples of the messages of `issue`.

use crate::issue::protocol::{ListIssues, ReadIssue};
use crate::issue::{Issue, NamedIssue, OpenIssue, OpenIssues};
use crate::protocol::samples::Samples;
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

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            Request::ListIssues(ListIssues {
                project: "app".parse().unwrap(),
            }),
            Request::ReadIssue(ReadIssue {
                project: "app".parse().unwrap(),
                number: 52,
            }),
        ],
        responses: vec![
            Response::OpenIssues(sample_open_issues()),
            Response::Issue(NamedIssue {
                issue: sample_issue(),
                is_closed: true,
            }),
        ],
        ..Samples::default()
    }
}
