//! The examples of the messages of `recheck`.

use std::time::Duration;

use crate::limit::GateLimit;
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::recheck::protocol::RecheckTask;
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            Request::RecheckTask(RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                more_time: Vec::new(),
            }),
            Request::RecheckTask(RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                more_time: vec![GateLimit {
                    name: "mutants".to_owned(),
                    timeout: Duration::from_mins(90),
                }],
            }),
        ],
        ..Samples::default()
    }
}
