//! The examples of the messages of `queue`.

use std::time::{Duration, UNIX_EPOCH};

use crate::dependency::Holder;
use crate::protocol::Request;
use crate::protocol::samples::Samples;
use crate::queue::{Priority, Reschedule, TakenOver, Turn, event};
use crate::start::event::samples::sample_conflict;
use crate::task::{TaskId, TaskState};

/// A turn of which everything is known.
#[must_use]
pub fn sample_turn() -> Turn {
    Turn {
        since: UNIX_EPOCH + Duration::from_millis(1_700_000_000_100),
        place: Some(2),
        taken_over: Some(TakenOver {
            priority: Priority::Urgent,
            from: TaskId::new(9).unwrap(),
        }),
        stuck_behind: vec![Holder {
            task: TaskId::new(4).unwrap(),
            state: TaskState::Dropped,
        }],
        conflict: Some(Box::new(sample_conflict())),
        same_files: vec![TaskId::new(3).unwrap()],
    }
}

#[must_use]
pub fn all() -> Samples {
    let change = |change| Request::ChangeTask {
        project: "app".parse().unwrap(),
        task: TaskId::new(7).unwrap(),
        change,
    };
    Samples {
        requests: vec![
            change(Reschedule {
                priority: Some(Priority::Low),
                after: vec![TaskId::new(5).unwrap()],
                not_after: vec![TaskId::new(4).unwrap(), TaskId::new(6).unwrap()],
                agent: Some("reviewer".to_owned()),
            }),
            change(Reschedule::default()),
        ],
        responses: event::samples::all(),
        ..Samples::default()
    }
}
