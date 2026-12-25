//! The examples of the messages of `project` and `stop`.

use std::time::{Duration, UNIX_EPOCH};

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::stop::{Stop, StoppedBy};

pub(crate) fn sample_stop() -> Stop {
    Stop {
        by: StoppedBy::Nook,
        reason: Some("while task 7 ran, hooks/pre-commit changed".to_owned()),
        at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
    }
}

pub(crate) fn all() -> Samples {
    let project = || "app".parse().unwrap();
    Samples {
        requests: vec![
            Request::RemoveProject { project: project() },
            Request::StopProject {
                project: project(),
                reason: Some("the disk is full".to_owned()),
                now: true,
            },
            Request::StopProject {
                project: project(),
                reason: None,
                now: false,
            },
            Request::StartProject { project: project() },
        ],
        responses: vec![
            Response::ProjectRemoved {
                removed_group: None,
            },
            Response::ProjectRemoved {
                removed_group: Some("Shop".parse().unwrap()),
            },
            Response::ProjectStop {
                stop: Some(sample_stop()),
            },
            Response::ProjectStop {
                stop: Some(Stop {
                    by: StoppedBy::User,
                    reason: None,
                    ..sample_stop()
                }),
            },
            Response::ProjectStop { stop: None },
        ],
        ..Samples::default()
    }
}
