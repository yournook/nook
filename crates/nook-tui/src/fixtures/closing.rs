//! Tasks whose pull request was closed without a merge.

use std::time::Duration;

use nook_protocol::dependency::Holder;
use nook_protocol::protocol::{Response, TaskNotClosed};
use nook_protocol::pull_request::PullRequestState;
use nook_protocol::queue::Turn;
use nook_protocol::task::{Task, TaskState};

use super::*;
use crate::app::App;
use crate::theme::Scheme;

/// Task 12 from the issue 47, whose pull request was closed. Nobody has decided.
fn closed_task() -> Task {
    Task {
        prompt: Some("Delete accounts never confirmed".to_owned()),
        issue: Some(issue(47)),
        closed_undecided: true,
        ..with_status(12, in_state(github(), PullRequestState::Closed), 60)
    }
}

/// Like [`closed_task`], but Nook wanted to retry the task, which was queued for a slot.
pub(crate) fn queued_and_closed() -> Task {
    let mut retries = serde_json::to_value(failed_with_retries(1, None).retries).unwrap();
    retries["began_last"] = true.into();
    // The retry began, so no other one is planned.
    retries["stop"]["failure"] = serde_json::Value::Null;
    Task {
        state: TaskState::Queued,
        previous_state: Some(TaskState::Failed),
        reason: "nook retried the task by itself, which waits for one of 1 slots".to_owned(),
        retries: serde_json::from_value(retries).unwrap(),
        ..closed_task()
    }
}

/// Like [`queued_and_closed`], but it waited for task 2, which runs.
pub(crate) fn waiting_and_closed() -> Task {
    let queued = queued_and_closed();
    Task {
        state: TaskState::Waiting,
        reason: "a task that it needs is not done".to_owned(),
        held_back_by: vec![Holder {
            task: id(2),
            state: TaskState::Running,
        }],
        turn: Some(Box::new(Turn {
            since: queued.state_since,
            place: None,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: Vec::new(),
        })),
        ..queued
    }
}

fn details(scheme: Scheme, size: (u16, u16), overview: &Task) -> App {
    let mut app = app(scheme, vec![overview.clone()]);
    render(&mut app, size.0, size.1);
    open(&mut app, results(overview), &named);
    app
}

pub(crate) fn closing_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let queued = Task {
        id: id(13),
        ..queued_and_closed()
    };
    let board = vec![
        task(2, TaskState::Running, "ready", 60),
        waiting_and_closed(),
        queued,
    ];
    vec![
        ("closing-details", details(scheme, size, &closed_task())),
        (
            "closing-queued",
            details(scheme, size, &queued_and_closed()),
        ),
        (
            "closing-waiting",
            details(scheme, size, &waiting_and_closed()),
        ),
        ("closing-board", app(scheme, board)),
    ]
}

/// Tells the app which merged tasks could not be closed, and why.
/// `state_event` is the one of the state that they had.
pub(crate) fn tell_not_closed(app: &mut App, state_event: u64, tasks: &[(u64, Option<&str>)]) {
    let tasks = tasks.iter().map(|&(task, why)| TaskNotClosed {
        task: id(task),
        state_event,
        why: why.map(str::to_owned),
        by_merge: false,
    });
    let tasks = tasks.collect();
    from_daemon(app, Update::Message(Response::TasksNotClosed { tasks }));
}

/// No event says that Nook could not close a merged task, or that this is over.
#[test]
fn what_is_shown_of_a_merged_task_is_read_again_whenever_it_is_not_closed_for_another_reason() {
    let merged = with_status(12, in_state(github(), PullRequestState::Merged), 5);
    let mut app = app(Scheme::Plain, vec![merged]);
    render(&mut app, 120, 34);
    app.open_details();
    app.settle_details();
    let mut is_read_again = |tasks: &[(u64, Option<&str>)]| {
        let before = app.wanted().unwrap().revision;
        tell_not_closed(&mut app, 1, tasks);
        app.wanted().unwrap().revision != before
    };
    assert!(!is_read_again(&[]));
    assert!(is_read_again(&[(12, None)]));
    assert!(!is_read_again(&[(11, Some("a lock")), (12, None)]));
    assert!(is_read_again(&[(12, Some("a lock"))]));
    assert!(!is_read_again(&[(12, Some("a lock"))]));
    assert!(is_read_again(&[(11, Some("a lock"))]));
    assert!(!is_read_again(&[]));
}

#[test]
fn a_task_whose_pull_request_was_closed_is_left_to_the_user() {
    crate::golden::golden_screens(closing_screens);
}

#[test]
fn a_task_whose_pull_request_was_closed_does_not_say_that_it_resumes_after_its_limit() {
    let waits = super::limit_wait::resumes_after(Duration::from_hours(3));
    let both = Task {
        id: id(12),
        state: waits.state,
        reason: waits.reason,
        limit_wait: waits.limit_wait,
        stopped_at_limit: waits.stopped_at_limit,
        ..closed_task()
    };
    assert!(crate::card::needs_you(&both));
    let mut board = app(Scheme::Plain, vec![both.clone()]);
    let board = text(&render(&mut board, 120, 34));
    let details = text(&render(
        &mut details(Scheme::Plain, (120, 34), &both),
        120,
        34,
    ));
    for shown in [board, details] {
        assert!(!shown.contains("resumes at"), "{shown}");
        assert!(!shown.contains("by itself"), "{shown}");
    }
}
