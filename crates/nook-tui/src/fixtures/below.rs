//! Boards whose chosen task needs a person, with why it does and what helps in the box below them.

use nook_core::cause::{Action, ActionKind};
use nook_core::config::OnFail;
use nook_core::task::{Task, TaskState};
use nook_core::usage::LimitKind;

use super::*;
use crate::app::App;
use crate::theme::Scheme;

/// The board behind the open details of `app`, which has what was read for them.
pub(crate) fn behind_the_details(mut app: App) -> App {
    press_keys(&mut app, "q");
    app.settle_details();
    app
}

/// The board with the task `overview` alone, after an answer about it.
pub(crate) fn answered(scheme: Scheme, overview: Task, results: Results) -> App {
    let mut app = app(scheme, vec![overview]);
    app.settle_details();
    give_results(&mut app, results);
    app
}

/// The board with a failed task for which these `actions` help.
pub(crate) fn failed_with(scheme: Scheme, actions: Vec<Action>) -> App {
    let overview = task(17, TaskState::Failed, "test: exit code 101", 25 * 60);
    let mut results = checked(results(&overview), "test", 101, OnFail::Fail);
    with_needs(&overview, &mut results.details);
    results.details.task.needs_you.as_mut().unwrap().actions = actions;
    answered(scheme, overview, results)
}

/// What a person does elsewhere, which goes on.
pub(crate) fn by_hand_does(does: &str) -> Action {
    Action {
        kind: ActionKind::CorrectOther,
        does: does.to_owned(),
        command: None,
        goes_on: true,
    }
}

pub(crate) fn below_screens(scheme: Scheme, _: (u16, u16)) -> Vec<(&'static str, App)> {
    let limited = at_limit(15, LimitKind::FiveHours, Duration::from_hours(2));
    let results_at_the_limit = results(&limited);
    let asks = with_status(12, mika_asks_for_changes(), 3600);
    let results_with_a_review = results(&asks);
    let failed = task(17, TaskState::Failed, "test: exit code 101", 25 * 60);
    let results_of_the_gate = checked(results(&failed), "lint", 0, OnFail::Fail);
    let results_of_the_gate = checked(results_of_the_gate, "test", 101, OnFail::Fail);
    let mut some_seen = six_reasons(scheme);
    render(&mut some_seen, 120, 34);
    vec![
        ("below-some-seen", behind_the_details(some_seen)),
        (
            "below-limit",
            answered(scheme, limited, results_at_the_limit),
        ),
        (
            "below-review",
            answered(scheme, asks, results_with_a_review),
        ),
        (
            "below-failed-gate",
            answered(scheme, failed.clone(), results_of_the_gate),
        ),
        ("below-not-closed", behind_the_details(not_closed(scheme))),
        ("below-not-read", app(scheme, vec![failed])),
    ]
}

#[test]
fn what_to_look_at_and_what_then_is_in_the_box_below_the_board() {
    for size in [(80, 24), (120, 34), (160, 40)] {
        for at in 0..below_screens(Scheme::Dark, size).len() {
            let make = || below_screens(Scheme::Dark, size).swap_remove(at).1;
            let name = below_screens(Scheme::Dark, size).swap_remove(at).0;
            crate::golden::golden_of(name, &crate::golden::TWO, size, make);
        }
    }
}
