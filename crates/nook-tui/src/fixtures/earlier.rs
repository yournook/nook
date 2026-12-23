//! Tasks that started from the changes of an earlier one.

use nook_core::earlier::Earlier;
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode};

use super::*;
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::theme::Scheme;

/// The passed task `id`, which has the commit `c0de0001` of task 1. That one has `now`.
fn later(id: u64, now: &str) -> Task {
    Task {
        earlier: vec![Earlier {
            task: TaskId::new(1).unwrap(),
            had: Some("c0de0001".to_owned()),
            now: Some(now.to_owned()),
        }],
        ..task(id, TaskState::Passed, "every gate passed", 60)
    }
}

/// The task 3, whose earlier task has another commit by now.
fn behind() -> Task {
    later(3, "c0de0002")
}

/// The details of `overview` after `key`.
fn details_after(scheme: Scheme, size: (u16, u16), overview: Task, key: Option<char>) -> App {
    let shown = results(&overview);
    let mut app = app(scheme, vec![overview]);
    render(&mut app, size.0, size.1);
    open(&mut app, shown, &named);
    if let Some(key) = key {
        app.event(Event::Key(KeyCode::Char(key).into()));
    }
    app
}

/// A task whose earlier task has not changed and one whose earlier task has, and how one
/// that failed gets the new changes.
pub(crate) fn earlier_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let board = vec![later(2, "c0de0001"), behind()];
    let failed = Task {
        state: TaskState::Failed,
        reason: "checks failed: \"test\" exited with code 1".to_owned(),
        ..behind()
    };
    let details = details_after(scheme, size, behind(), None);
    let update = details_after(scheme, size, failed, Some('U'));
    vec![
        ("earlier", app(scheme, board)),
        ("earlier_details", details),
        ("earlier_update", update),
    ]
}

#[test]
fn a_task_says_that_an_earlier_one_changed() {
    crate::golden::golden_screens(&crate::golden::TWO, earlier_screens);
}

#[test]
fn an_update_is_offered_only_if_it_can_bring_something_in() {
    let behind_in = |state| Task { state, ..behind() };
    for (task, is_offered) in [
        (task(2, TaskState::Passed, "every gate passed", 1), false),
        (later(2, "c0de0001"), false),
        (behind(), true),
        (behind_in(TaskState::NeedsReview), true),
        (behind_in(TaskState::Failed), true),
        (behind_in(TaskState::Error), false),
        (behind_in(TaskState::Verifying), false),
    ] {
        let offered = Action::offered(&task).contains(&Action::Update);
        assert_eq!(offered, is_offered, "{} {:?}", task.state, task.earlier);
    }
}

#[test]
fn an_update_that_is_not_possible_says_why() {
    let running = Task {
        state: TaskState::Running,
        ..behind()
    };
    let rejected = Task {
        state: TaskState::Failed,
        previous_state: Some(TaskState::NeedsReview),
        ..behind()
    };
    for (task, why) in [
        (
            later(2, "c0de0001"),
            "Task 2 has the last changes of the tasks that it needs.",
        ),
        (running, "Task 3 is running, so it cannot be updated."),
        (rejected, "You rejected task 3, so it cannot be updated."),
    ] {
        let app = details_after(Scheme::Plain, (120, 34), task, Some('U'));
        assert!(app.form.is_none(), "{why}");
        assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
    }
}
