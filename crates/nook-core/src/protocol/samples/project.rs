//! The examples of the messages of `project`.

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::RemoveProject {
            project: "app".parse().unwrap(),
        }],
        responses: vec![Response::ProjectRemoved],
        ..Samples::default()
    }
}
