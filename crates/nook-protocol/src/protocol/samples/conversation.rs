use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

pub fn all() -> Samples {
    Samples {
        requests: vec![Request::StartConversation {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            run: None,
        }],
        ..Samples::default()
    }
}
