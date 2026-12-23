//! Tasks that wait for others.

use nook_core::dependency::Holder;
use nook_core::event::{Conflicting, StartConflict};
use nook_core::queue::Turn;
use nook_core::task::{Task, TaskId, TaskState};

use super::*;
use crate::app::App;
use crate::theme::Scheme;

/// The task `id`, which waits for the task `on` and is stuck behind the Dropped task 1.
pub(crate) fn stuck(id: u64, on: (u64, TaskState)) -> Task {
    let holder = |(id, state)| Holder {
        task: TaskId::new(id).unwrap(),
        state,
    };
    let waiting = task(
        id,
        TaskState::Waiting,
        "a task that it needs is not done",
        40,
    );
    Task {
        held_back_by: vec![holder(on)],
        turn: Some(Turn {
            since: waiting.state_since,
            place: None,
            taken_over: None,
            stuck_behind: vec![holder((1, TaskState::Dropped))],
            conflict: None,
        }),
        ..waiting
    }
}

/// The task `id`, which cannot start because the changes of the tasks 2 and 3 conflict.
pub(crate) fn conflicted(id: u64) -> Task {
    let conflicting = |id| Conflicting {
        task: TaskId::new(id).unwrap(),
        state: TaskState::Passed,
        commit: Some(format!("c{id}")),
    };
    let conflict = StartConflict {
        tasks: vec![conflicting(2), conflicting(3)],
        files: vec!["src/lib.rs".to_owned()],
    };
    let waiting = task(id, TaskState::Waiting, &conflict.to_string(), 40);
    Task {
        turn: Some(Turn {
            since: waiting.state_since,
            place: None,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: Some(Box::new(conflict)),
        }),
        ..waiting
    }
}

/// Two tasks behind a dropped one, above a task that ended with an error. After that, a task
/// that needs two whose changes conflict.
pub(crate) fn queue_screens(scheme: Scheme, _: (u16, u16)) -> Vec<(&'static str, App)> {
    let tasks = vec![
        task(1, TaskState::Dropped, "dropped by the user", 60),
        stuck(2, (1, TaskState::Dropped)),
        stuck(3, (2, TaskState::Waiting)),
        task(4, TaskState::Error, "setup exited with code 1", 25 * 60),
    ];
    let conflict = vec![
        task(2, TaskState::Passed, "every gate passed", 60),
        task(3, TaskState::Passed, "every gate passed", 50),
        conflicted(4),
    ];
    vec![
        ("stuck", app(scheme, tasks)),
        ("start_conflict", app(scheme, conflict)),
    ]
}

#[test]
fn a_task_that_waits_forever_is_among_those_that_need_the_user() {
    crate::golden::golden_screens(&crate::golden::TWO, queue_screens);
}
