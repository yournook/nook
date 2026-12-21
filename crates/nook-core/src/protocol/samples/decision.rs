//! The examples of the messages of `decision`.

use crate::decision::protocol::{DecideTask, TaskDecided};
use crate::event::Verdict;
use crate::protocol::samples::Samples;
use crate::protocol::samples::status::sample_task;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![
            Request::DecideTask(DecideTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
                verdict: Verdict::Approved { reason: None },
            }),
            Request::DecideTask(DecideTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: Some(2),
                verdict: Verdict::Approved {
                    reason: Some("the empty change is intended".to_owned()),
                },
            }),
            Request::DecideTask(DecideTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: Some(1),
                verdict: Verdict::Rejected {
                    reason: "the change is wrong".to_owned(),
                },
            }),
        ],
        responses: vec![Response::TaskDecided(TaskDecided {
            task: sample_task(),
            is_pushed: true,
        })],
        ..Samples::default()
    }
}
