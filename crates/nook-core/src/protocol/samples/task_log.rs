//! The examples of the messages of `task_log`.

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            Request::DeleteLogs {
                project: "app".parse().unwrap(),
                task: Some(TaskId::new(7).unwrap()),
            },
            Request::DeleteLogs {
                project: "app".parse().unwrap(),
                task: None,
            },
        ],
        responses: vec![Response::LogsDeleted {
            tasks: vec![TaskId::new(7).unwrap()],
        }],
        ..Samples::default()
    }
}
