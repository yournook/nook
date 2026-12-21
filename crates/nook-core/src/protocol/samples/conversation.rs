//! The examples of the messages of `conversation`.

use crate::conversation::protocol::StartConversation;
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::StartConversation(StartConversation {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        })],
        ..Samples::default()
    }
}
