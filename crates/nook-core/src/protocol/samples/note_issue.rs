//! The examples of the messages of `note_issue`.

use crate::note_issue::event::samples::sample_issue_opened;
use crate::note_issue::protocol::{DraftIssue, OpenIssue};
use crate::note_issue::{IssueDraft, event};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

fn sample_draft() -> IssueDraft {
    IssueDraft {
        run: 1,
        repository: "yournook/app".to_owned(),
        title: "the docs".to_owned(),
        body: "the docs\nare wrong\n\n---\nFrom a note.\n".to_owned(),
    }
}

pub(crate) fn all() -> Samples {
    let mut responses = vec![
        Response::IssueDraft(Box::new(sample_draft())),
        Response::IssueOpened(sample_issue_opened()),
    ];
    responses.extend(event::samples::all());
    Samples {
        requests: vec![
            Request::DraftIssue(DraftIssue {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
            }),
            Request::DraftIssue(DraftIssue {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: Some(2),
            }),
            Request::OpenIssue(OpenIssue {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                confirmed: sample_draft(),
            }),
        ],
        responses,
        ..Samples::default()
    }
}
