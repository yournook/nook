//! A project that is stopped: at the top of its board, in the list of projects, and in the
//! dialogs that stop and start it.

use nook_core::protocol::Response;
use nook_core::stop::{Stop, StoppedBy};
use ratatui::crossterm::event::{Event, KeyCode};

use super::*;
use crate::app::{App, Bottom, Update};
use crate::asker::Work;
use crate::fixtures::answers::Asked;
use crate::project_form::Change;
use crate::theme::Scheme;

/// Tells `app` whether the project with the number `number` is stopped.
fn tell_stop(app: &mut App, number: u64, stop: Option<Stop>) {
    app.daemon(number, Update::Message(Response::ProjectStop { stop }));
}

/// The user stopped it at 07:12, and Nook the day before.
fn stop(by: StoppedBy, reason: Option<&str>) -> Stop {
    let ago = match by {
        StoppedBy::User => Duration::from_mins(48),
        StoppedBy::Nook => Duration::from_hours(20),
    };
    Stop {
        by,
        reason: reason.map(str::to_owned),
        at: now() - ago,
    }
}

/// The projects of the design, of which `app` is stopped by the user, and `api`, whose tasks
/// need the user, and `docs`, which has none, by Nook.
fn stopped(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = managing(scheme);
    render(&mut app, size.0, size.1);
    let full = stop(StoppedBy::User, Some("the disk is full"));
    tell_stop(&mut app, 1, Some(full));
    let hook = "while task 3 ran, hooks/pre-commit changed, which every later task would run with";
    let hook = stop(StoppedBy::Nook, Some(hook));
    tell_stop(&mut app, 2, Some(hook.clone()));
    tell_stop(&mut app, 4, Some(hook));
    app
}

/// The stopped projects after `keys`.
fn after_keys(scheme: Scheme, size: (u16, u16), keys: &str) -> App {
    let mut app = stopped(scheme, size);
    press_keys(&mut app, keys);
    app
}

pub(crate) fn stop_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |keys| after_keys(scheme, size, keys);
    let mut stops = managing(scheme);
    press_keys(&mut stops, "\u{10}s");
    vec![
        ("stopped-board", after("")),
        ("stopped-list", after("\u{10}")),
        ("stopped-by-nook", after("\u{10}2\n")),
        ("stop-project", stops),
        ("start-project", after("\u{10}js")),
    ]
}

#[test]
fn a_stopped_project_says_why_and_how_to_start_it_on_its_board_and_in_the_list() {
    crate::golden::golden_screens(&crate::golden::ALL, stop_screens);
}

/// The row of `app` in 80 columns that has `needle`.
#[track_caller]
fn row_with(app: &mut App, needle: &str) -> String {
    let screen = text(&render(app, 80, 24));
    let row = screen.lines().find(|row| row.contains(needle));
    row.unwrap_or_else(|| panic!("no {needle}: {screen}"))
        .to_owned()
}

#[test]
fn a_long_reason_leaves_room_for_the_keys_and_a_lost_connection_matters_more() {
    let mut app = stopped(Scheme::Plain, (80, 24));
    press_keys(&mut app, "\u{10}2\n");
    let row = row_with(&mut app, "Nook stopped the project: while task 3");
    let keys = " ctrl+p and then s starts it again.";
    assert!(row.ends_with(keys), "{row}");
    press_keys(&mut app, "\u{10}");
    render(&mut app, 120, 34);
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains(". s starts it again."), "{screen}");

    app.daemon(2, Update::Lost("the daemon is gone".to_owned()));
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains("Connection lost"), "{screen}");
    assert!(!screen.contains("starts it again"), "{screen}");
    // Both marks are after the name.
    assert!(screen.contains("api ! ■"), "{screen}");
}

/// What the dialog asked for with `enter`.
#[track_caller]
fn confirmed(app: &mut App) -> (u64, Work) {
    app.event(Event::Key(KeyCode::Enter.into()));
    let ask = app.asks.pop().expect("nothing was asked");
    let (form, Asked::Project(work)) = answers::asked(ask) else {
        panic!("something else was asked");
    };
    (form, work)
}

#[test]
fn s_in_the_list_stops_the_project_with_a_reason_and_starts_a_stopped_one() {
    let mut app = managing(Scheme::Plain);
    render(&mut app, 80, 24);
    let project = app.spaces.shown().project.clone();
    press_keys(&mut app, "\u{10}sThe disk is full");
    let (form, work) = confirmed(&mut app);
    let reason = "The disk is full".to_owned();
    assert_eq!(work, Work::Stop(project.clone(), reason));
    // Nothing is known yet, also if the answer never comes.
    assert!(app.spaces.shown().live.stop().is_none());
    app.answered(answers::refused(
        form,
        Asked::Project(work.clone()),
        "no daemon",
    ));
    let form_of = |app: &App| app.project_form.as_ref().map(|form| form.error.clone());
    assert_eq!(form_of(&app), Some(Some("No daemon".to_owned())));

    let (form, _) = confirmed(&mut app);
    app.answered(answers::granted(&app, form, Asked::Project(work)));
    assert!(app.project_form.is_none());
    assert_eq!(app.bottom, Bottom::done("Stopped app."));
    assert!(app.list_has_keys());

    tell_stop(&mut app, 1, Some(stop(StoppedBy::User, None)));
    row_with(&mut app, "The project is stopped. s starts it again.");
    press_keys(&mut app, "s");
    row_with(&mut app, "Its tasks go on in the order of the queue.");
    // It has no field, so this is no reason.
    press_keys(&mut app, "x");
    let (form, work) = confirmed(&mut app);
    assert_eq!(work, Work::Start(project));
    app.answered(answers::granted(&app, form, Asked::Project(work)));
    assert_eq!(app.bottom, Bottom::done("Started app."));

    tell_stop(&mut app, 1, None);
    let screen = text(&render(&mut app, 80, 24));
    assert!(!screen.contains("starts it again"), "{screen}");
}

#[test]
fn an_answer_that_comes_after_the_dialog_was_closed_says_what_did_not_happen() {
    let mut app = managing(Scheme::Plain);
    let project = app.spaces.shown().project.clone();
    for (change, said) in [
        (Change::Stop(project.clone()), "app was not stopped: no"),
        (Change::Start(project), "app was not started: no"),
    ] {
        app.answered(answers::project_changed(99, change, Err("no".to_owned())));
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    }
}

#[test]
fn without_a_project_s_does_nothing() {
    let mut app = no_project(Scheme::Plain);
    press_keys(&mut app, "s");
    assert!(app.project_form.is_none() && app.asks.is_empty());
}
