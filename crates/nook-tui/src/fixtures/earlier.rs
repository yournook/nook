//! Tasks that started from the changes of an earlier one.

use nook_core::earlier::Earlier;
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode};

use super::*;
use crate::action::Action;
use crate::app::App;
use crate::theme::Scheme;

/// The passed task `id`, which has the commit `c0de0001` of task 1. That one has `now`.
fn later(id: u64, now: &str, is_merged: bool) -> Task {
    Task {
        earlier: vec![Earlier {
            task: TaskId::new(1).unwrap(),
            had: Some("c0de0001".to_owned()),
            now: Some(now.to_owned()),
            is_merged,
        }],
        ..task(id, TaskState::Passed, "every gate passed", 60)
    }
}

/// The task 3, whose earlier task has another commit by now.
fn behind() -> Task {
    later(3, "c0de0002", false)
}

/// The details of task 3 after `key`.
fn details_after(scheme: Scheme, size: (u16, u16), key: Option<char>) -> App {
    let overview = behind();
    let mut app = app(scheme, vec![overview.clone()]);
    render(&mut app, size.0, size.1);
    open(&mut app, results(&overview), &named);
    if let Some(key) = key {
        app.event(Event::Key(KeyCode::Char(key).into()));
    }
    app
}

/// A task that waits for the merge of the earlier one and one whose earlier task changed,
/// and what can be done with the second.
pub(crate) fn earlier_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let board = vec![later(2, "c0de0001", false), behind()];
    let mut early = details_after(scheme, size, Some('p'));
    let form = early.form.as_ref().expect("a dialog is open").number;
    let mut too_early = plan(3, None);
    too_early.target.early = behind().too_early();
    early.answered(answers::plan(form, Ok(too_early)));
    vec![
        ("earlier", app(scheme, board)),
        ("earlier_details", details_after(scheme, size, None)),
        ("earlier_update", details_after(scheme, size, Some('U'))),
        ("earlier_pull_request", early),
    ]
}

#[test]
fn a_task_says_what_it_waits_for_and_that_an_earlier_one_changed() {
    crate::golden::golden_screens(&crate::golden::TWO, earlier_screens);
}

#[test]
fn an_update_is_offered_only_if_it_can_bring_something_in() {
    let conflicts = |state| Task { state, ..behind() };
    for (task, is_offered) in [
        (task(2, TaskState::Passed, "every gate passed", 1), false),
        (later(2, "c0de0001", false), false),
        (later(2, "c0de0001", true), true),
        (behind(), true),
        (conflicts(TaskState::NeedsReview), true),
        (conflicts(TaskState::Failed), true),
        (conflicts(TaskState::Error), false),
        (conflicts(TaskState::Verifying), false),
    ] {
        let offered = Action::offered(&task).contains(&Action::Update);
        assert_eq!(offered, is_offered, "{} {:?}", task.state, task.earlier);
    }
}
