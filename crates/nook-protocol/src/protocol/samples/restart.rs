use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};

pub fn all() -> Samples {
    Samples {
        requests: vec![Request::RestartDaemon],
        responses: vec![Response::RestartPlanned { active_tasks: 2 }],
        ..Samples::default()
    }
}
