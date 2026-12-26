//! The examples of the messages of `resume`.

use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

fn sample_resume(prompt: Option<&str>, or_retry: bool) -> Request {
    Request::ResumeTask {
        project: "app".parse().unwrap(),
        task: TaskId::new(7).unwrap(),
        prompt: prompt.map(str::to_owned),
        or_retry,
    }
}

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            sample_resume(None, false),
            sample_resume(Some("keep the old name"), false),
            sample_resume(None, true),
        ],
        ..Samples::default()
    }
}
