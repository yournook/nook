//! The examples of the messages of `task_log`.

use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;
use crate::task_log::protocol::{DeleteLogs, LogsDeleted};

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            Request::DeleteLogs(DeleteLogs {
                project: "app".parse().unwrap(),
                task: Some(TaskId::new(7).unwrap()),
            }),
            Request::DeleteLogs(DeleteLogs {
                project: "app".parse().unwrap(),
                task: None,
            }),
        ],
        responses: vec![Response::LogsDeleted(LogsDeleted {
            tasks: vec![TaskId::new(7).unwrap()],
        })],
        ..Samples::default()
    }
}
