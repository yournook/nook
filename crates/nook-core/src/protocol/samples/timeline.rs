//! The examples of the messages about the history of a task.

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;
use crate::timeline::samples::sample_timeline;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::ShowHistory {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        }],
        responses: vec![Response::TaskHistory(sample_timeline())],
        ..Samples::default()
    }
}
