//! The examples of the messages about the changes of earlier tasks.

use crate::earlier::event;
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::UpdateTask {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        }],
        responses: event::samples::all(),
        ..Samples::default()
    }
}
