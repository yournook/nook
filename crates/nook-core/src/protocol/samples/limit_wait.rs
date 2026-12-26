//! The examples of the messages of `limit_wait`.

use crate::limit_wait::event;
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::DeclineResume {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        }],
        responses: event::samples::all(),
        ..Samples::default()
    }
}
