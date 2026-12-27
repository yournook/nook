//! The examples of the messages of `retry_stop`.

use std::time::{Duration, UNIX_EPOCH};

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::retry_stop::{RetryStop, event};
use crate::task::TaskId;

pub(crate) fn sample_retry_stop() -> RetryStop {
    RetryStop {
        task: TaskId::new(7).unwrap(),
        at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
    }
}

pub(crate) fn all() -> Samples {
    let mut responses = vec![
        Response::RetryStop {
            stop: Some(sample_retry_stop()),
        },
        Response::RetryStop { stop: None },
    ];
    responses.extend(event::samples::all());
    Samples {
        requests: vec![Request::AllowRetries {
            project: "app".parse().unwrap(),
        }],
        responses,
        ..Samples::default()
    }
}
