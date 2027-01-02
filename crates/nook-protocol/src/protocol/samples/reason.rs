use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::reason::event;
use crate::task::TaskId;

pub fn all() -> Samples {
    Samples {
        requests: vec![Request::SeeReasons {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            run: None,
            reasons: event::samples::sample_reasons(),
        }],
        responses: event::samples::all(),
        ..Samples::default()
    }
}
