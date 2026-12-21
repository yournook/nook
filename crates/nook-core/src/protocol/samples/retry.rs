//! The examples of the messages of `retry`.

use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::retry::protocol::RetryTask;
use crate::task::TaskId;

fn sample_retry(prompt: Option<&str>, agent: Option<&str>) -> Request {
    Request::RetryTask(RetryTask {
        project: "app".parse().unwrap(),
        task: TaskId::new(7).unwrap(),
        prompt: prompt.map(str::to_owned),
        agent: agent.map(str::to_owned),
    })
}

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            sample_retry(None, None),
            sample_retry(Some("fix the lint"), Some("plain")),
        ],
        ..Samples::default()
    }
}
