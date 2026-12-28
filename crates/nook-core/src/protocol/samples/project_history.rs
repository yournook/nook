//! The examples of the messages about the history of a project.

use std::time::{Duration, UNIX_EPOCH};

use crate::project_history::{ProjectEntry, ProjectHistory, ProjectWhat};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;
use crate::timeline::By;

pub(crate) fn all() -> Samples {
    let entry = |minute: u64, what, by, reason: &str| ProjectEntry {
        at: UNIX_EPOCH + Duration::from_secs(1_700_000_000 + minute * 60),
        what,
        by: Some(by),
        reason: Some(reason.to_owned()),
        task: None,
    };
    let retries = "stopped by Nook: 5 failed in a row, the last one in task 7";
    Samples {
        requests: vec![Request::ShowProjectHistory {
            project: "app".parse().unwrap(),
        }],
        responses: vec![Response::ProjectHistory(ProjectHistory {
            left_out: 2,
            entries: vec![
                entry(0, ProjectWhat::Stopped, By::User, "by you: a \"full\" disk"),
                entry(1, ProjectWhat::Started, By::User, "by you"),
                ProjectEntry {
                    task: Some(TaskId::new(7).unwrap()),
                    ..entry(2, ProjectWhat::RetriesStopped, By::Nook, retries)
                },
                entry(
                    3,
                    ProjectWhat::RetriesAllowed,
                    By::User,
                    "allowed again by you",
                ),
                ProjectEntry {
                    by: None,
                    reason: None,
                    ..entry(4, ProjectWhat::Unreadable, By::Nook, "")
                },
            ],
        })],
        ..Samples::default()
    }
}
