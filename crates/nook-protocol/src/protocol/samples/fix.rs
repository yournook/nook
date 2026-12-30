//! The examples of the messages of `fix`.

use crate::fix::{Fault, FaultReport, FixPlan};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

/// One of every fault.
#[must_use]
pub fn sample_faults() -> Vec<Fault> {
    vec![
        Fault::GateNotPassed {
            name: "lint".to_owned(),
        },
        Fault::EarlierConflict {
            tasks: "task 5 and task 6".to_owned(),
        },
        Fault::BaseConflict {
            base: "main".to_owned(),
        },
        Fault::Conflict {
            base: "main".to_owned(),
        },
        Fault::ChangesRequested {
            by: vec!["mika".to_owned()],
        },
        Fault::CheckFailed {
            name: "test".to_owned(),
        },
        Fault::Closed,
    ]
}

#[must_use]
pub fn all() -> Samples {
    Samples {
        requests: vec![
            Request::PlanFix {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                adds: 10,
            },
            Request::FixTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                faults: sample_faults(),
                prompt: "Fix it.".to_owned(),
                as_of: 30,
                agent: None,
            },
        ],
        responses: vec![Response::FixPlan(Box::new(FixPlan {
            faults: vec![FaultReport {
                fault: Fault::CheckFailed {
                    name: "test".to_owned(),
                },
                details: vec!["test a ... FAILED".to_owned()],
            }],
            pull_request: Some(40),
            prompt: "Fix it.".to_owned(),
            ignored_comments: 2,
            as_of: 30,
        }))],
        ..Samples::default()
    }
}
