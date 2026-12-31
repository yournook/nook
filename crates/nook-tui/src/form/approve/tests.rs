use nook_protocol::event::Verdict;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::task::{Task, TaskState};

use crate::action::Action;
use crate::app::{App, Bottom};
use crate::fixtures::answers;
use crate::fixtures::*;
use crate::form::tests::{board, done, nothing_sent, only_request, said_of};
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

#[test]
fn after_the_approval_of_a_task_without_changes_the_board_goes_to_the_next_one() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    let without_changes = |state| Task {
        commit: None,
        ..task(1, state, "why", 1)
    };
    put(&mut app, without_changes(TaskState::NeedsReview));
    type_keys(&mut app, "a");
    screen(&mut app, (120, 34));
    let shown = results(&without_changes(TaskState::NeedsReview));
    give_results(&mut app, shown);
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);
    let sent = only_request(&mut app);
    done(&mut app, sent, without_changes(TaskState::Passed).into());

    assert_eq!(app.spaces.shown().selected, Some(id(2)));
}

#[test]
fn a_decision_names_the_run_that_was_shown() {
    let decided_run = |app: &mut App| {
        press(app, KeyCode::Enter);
        let (form, purpose, request) = only_request(app);
        match request {
            Request::DecideTask { run, .. } => (form, purpose, run),
            other => panic!("{other:?}"),
        }
    };
    let after = |runs| Task {
        runs,
        ..task(1, TaskState::NeedsReview, "why", 1)
    };
    let results_of = |runs| {
        let mut results = results(&after(runs));
        results.details.runs = runs;
        results
    };

    let mut app = app(Scheme::Plain, vec![after(1)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "a");
    give_results(&mut app, results_of(1));
    render(&mut app, 120, 34);
    assert_eq!(decided_run(&mut app).2, Some(1));
    press(&mut app, KeyCode::Esc);

    type_keys(&mut app, "rToo slow");
    // Another client had the gates run again.
    put(&mut app, after(2));
    let (form, purpose, run) = decided_run(&mut app);
    assert_eq!(run, Some(1));
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("task 1 ran again since you looked at it".to_owned()),
    ));
    // The user knows that now.
    assert_eq!(decided_run(&mut app).2, Some(2));
}

#[test]
fn after_an_approval_the_message_asks_for_no_key_if_nook_pushes_the_task() {
    let task = task(1, TaskState::Passed, "approved by the user", 1);
    let approve = crate::form::Purpose::Act(Action::Approve, id(1));
    for (is_pushed, says) in [
        (true, "nook pushes it to a pull request."),
        (false, "p opens a pull request."),
    ] {
        let task = task.clone();
        let decided = Response::TaskDecided {
            task: Box::new(task.into()),
            is_pushed,
        };
        let said = format!("Approved task 1. {says} Nothing is merged.");
        let expected = Bottom::Message(said);
        assert_eq!(said_of(approve, &decided, true), expected);
    }
}

#[test]
fn an_approval_from_the_list_waits_until_the_reasons_were_shown() {
    let size = (80, 24);
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, size.0, size.1);
    assert_eq!(app.wanted(), None, "the choice was just made");

    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.wanted().unwrap().task, overview.id);
    press(&mut app, KeyCode::Enter);
    let shown = screen(&mut app, size);
    assert!(
        shown.contains("The reasons are still being read."),
        "{shown}"
    );
    nothing_sent(&mut app);

    give_results(&mut app, results);
    let shown = screen(&mut app, size);
    for line in [
        "Approve task 18 with all 4 reasons?",
        "● Protected file changed  tests/login.rs",
        "● High risk",
        "● Gate not passed         lint",
        "● No gate                 The task has no gate",
        "You have not looked at 4 of 4 (●).",
        "Nothing is merged.",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }

    type_keys(&mut app, " The tests were wrong ");
    press(&mut app, KeyCode::Enter);
    let (_, _, request) = only_request(&mut app);
    let expected = Request::DecideTask {
        project: "app".parse().unwrap(),
        task: overview.id,
        run: Some(1),
        verdict: Verdict::Approved {
            reason: Some("The tests were wrong".to_owned()),
        },
    };
    assert_eq!(request, expected);
}

/// Whoever is faster than the screen has not seen them, although they were read.
#[test]
fn an_approval_from_the_board_waits_until_its_dialog_has_shown_the_reasons() {
    let size = (120, 34);
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, size.0, size.1);
    give_results(&mut app, results);
    render(&mut app, size.0, size.1);

    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, size);
    for line in [
        "The reasons have just been read. Look at them first.",
        "● Protected file changed  tests/login.rs",
        "● No gate                 The task has no gate",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }

    press(&mut app, KeyCode::Enter);
    let (_, _, request) = only_request(&mut app);
    assert!(matches!(request, Request::DecideTask { .. }), "{request:?}");
}

#[test]
fn reasons_that_are_out_of_date_or_could_not_be_read_are_not_approved() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);
    press(&mut app, KeyCode::Char('a'));

    // Something happened to the task, and its results were not read again.
    put(&mut app, overview.clone());
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(screen(&mut app, (120, 34)).contains("still being read"));

    let revision = app.wanted().unwrap().revision;
    app.read(crate::reader::Read::Results {
        project: app.spaces.shown().project.clone(),
        task: overview.id,
        revision,
        results: Err("the daemon does not run".to_owned()),
    });
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("could not be read: the daemon does not run"),
        "{shown}"
    );
}

#[test]
fn the_signals_that_were_looked_at_are_marked_in_the_approval() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);

    press(&mut app, KeyCode::Char('a'));

    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("○ Protected file changed  tests/login.rs"),
        "{shown}"
    );
    assert!(
        shown.contains("You have not looked at 3 of 4 (●)."),
        "{shown}"
    );
}

#[test]
fn every_reason_can_be_reached_when_there_are_more_than_rows() {
    let (overview, mut results) = several_signals();
    let one = results.details.signals[3].clone();
    results.details.signals = (0..30)
        .map(|number| nook_protocol::event::Signal {
            detail: format!("reason {number}."),
            ..one.clone()
        })
        .collect();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('a'));
    give_results(&mut app, results);

    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..30 {
        let shown = screen(&mut app, (80, 24));
        assert!(shown.contains("enter Approve"), "{shown}");
        assert!(shown.contains("You have not looked at 30 of 30"), "{shown}");
        seen.extend((0..30).filter(|number| shown.contains(&format!("reason {number}."))));
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(seen.len(), 30);
    // It stops at the end, so one step back shows another first one.
    let last = screen(&mut app, (80, 24));
    press(&mut app, KeyCode::Up);
    assert_ne!(screen(&mut app, (80, 24)), last);
}

#[test]
fn an_approval_is_not_confirmed_before_the_reasons_were_drawn() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results.clone());
    press(&mut app, KeyCode::Char('a'));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);

    // The same after they were read again for another event.
    render(&mut app, 120, 34);
    put(&mut app, overview);
    app.settle_details();
    give_results(&mut app, results);
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    render(&mut app, 120, 34);
    press(&mut app, KeyCode::Enter);
    only_request(&mut app);
}

#[test]
fn details_do_not_take_over_reasons_that_could_not_be_read_again() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);
    put(&mut app, overview.clone());
    app.settle_details();
    let revision = app.wanted().unwrap().revision;
    app.read(crate::reader::Read::Results {
        project: app.spaces.shown().project.clone(),
        task: overview.id,
        revision,
        results: Err("the daemon does not run".to_owned()),
    });

    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('a'));
    render(&mut app, 120, 34);
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
}
