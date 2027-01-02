use std::time::Duration;

use crate::limit::GateLimit;
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::task::TaskId;

pub fn all() -> Samples {
    Samples {
        requests: vec![
            Request::RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
                more_time: Vec::new(),
                seen: None,
            },
            Request::RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
                more_time: Vec::new(),
                seen: Some("ba5eba11".to_owned()),
            },
            Request::RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
                more_time: vec![GateLimit {
                    name: "mutants".to_owned(),
                    timeout: Duration::from_mins(90),
                }],
                seen: None,
            },
        ],
        ..Samples::default()
    }
}
