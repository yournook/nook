use nook_protocol::line_note::{LineNote, Side};
use nook_protocol::protocol::Request;
use nook_protocol::task::{Task, TaskState};

use crate::action::Action;
use crate::app::{App, Bottom};
use crate::details::Pane;
use crate::fixtures::*;
use crate::form::Purpose;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);

fn opened(notes: Vec<LineNote>) -> App {
    review(Scheme::Plain, SIZE, notes)
}

fn shown(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

fn at(app: &App) -> Option<usize> {
    app.details.as_ref().unwrap().chosen_reason()
}

/// The text of what was chosen is read and on the screen.
fn reads(app: &mut App) -> String {
    app.settle_details();
    answer(app, &text_like_the_design);
    shown(app)
}

fn asks_for(app: &App) -> Option<Action> {
    match &app.form.as_ref()?.purpose {
        Purpose::Act(action, _) => Some(*action),
        _ => None,
    }
}

#[test]
fn both_reasons_for_a_file_are_one_entry_and_stand_above_its_changes() {
    let mut app = opened(Vec::new());
    press_keys(&mut app, "g");
    let shown = reads(&mut app);
    assert!(shown.contains("▌ Protected file change…"), "{shown}");
    assert!(shown.contains("Protected file changed :20"), "{shown}");
    assert!(shown.contains("High risk :24"), "{shown}");
    assert!(shown.contains("It is about logins"), "{shown}");
}

#[test]
fn enter_goes_through_all_there_is_and_then_asks_before_it_approves() {
    let mut app = opened(Vec::new());
    let total = app.details.as_ref().unwrap().reasons().count();
    let mut left = total - 1;
    while left > 0 {
        let shown = reads(&mut app);
        assert!(shown.contains(&format!("Next, {left} left")), "{shown}");
        press_keys(&mut app, "\n");
        assert!(app.form.is_none());
        left -= 1;
    }
    let shown = reads(&mut app);
    assert!(shown.contains(&format!("Approve all {total}")), "{shown}");
    press_keys(&mut app, "\n");
    assert_eq!(asks_for(&app), Some(Action::Approve));
}

#[test]
fn a_new_note_makes_enter_reject_and_an_older_one_does_not() {
    let mut app = opened(two_notes());
    let now = reads(&mut app);
    assert!(now.contains("Reject with 2 notes"), "{now}");
    press_keys(&mut app, "\n");
    assert_eq!(asks_for(&app), Some(Action::Reject));

    let of_an_earlier_run = two_notes()
        .into_iter()
        .map(|note| LineNote { run: 0, ..note });
    let mut app = opened(of_an_earlier_run.collect());
    let now = reads(&mut app);
    assert!(now.contains("Next, "), "{now}");
    // It goes along all the same.
    press_keys(&mut app, "r");
    let now = shown(&mut app);
    assert!(now.contains("2 notes on lines go along:"), "{now}");
}

#[test]
fn the_keys_choose_what_to_look_at_or_scroll_what_shows_it() {
    let mut app = opened(Vec::new());
    let last = app.details.as_ref().unwrap().reasons().count() - 1;
    for (keys, expected) in [
        ("g", 0),
        ("j", 1),
        ("k", 0),
        ("k", 0),
        ("G", last),
        ("j", last),
    ] {
        press_keys(&mut app, keys);
        assert_eq!(at(&app), Some(expected), "{keys}");
    }
    press_keys(&mut app, "gl");
    assert_eq!(app.details.as_ref().unwrap().pane, Pane::Text);
    press_keys(&mut app, "j");
    assert_eq!(at(&app), Some(0));
}

#[test]
fn w_shows_all_details_until_it_is_pressed_again() {
    let mut app = opened(Vec::new());
    assert!(app.reviews());
    press_keys(&mut app, "w");
    assert!(!app.reviews());
    let all = shown(&mut app);
    assert!(all.contains("Asked  from GitHub"), "{all}");
    press_keys(&mut app, "w");
    assert!(app.reviews());
}

#[test]
fn a_task_that_waits_for_nobody_has_all_details_and_w_says_why() {
    let overview = task(1, TaskState::Passed, "every check passed", 60);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    app.shows_all = false;
    open(&mut app, results(&overview), &named);
    assert!(!app.reviews());
    press_keys(&mut app, "w");
    assert!(!app.shows_all, "the next task that waits has its review");
    let says = "Only a task that waits for you has a review.";
    assert!(matches!(&app.bottom, Bottom::Wrong(why) if why == says));
}

#[test]
fn a_small_terminal_says_which_of_how_many_it_is() {
    let mut app = review(Scheme::Plain, (80, 24), Vec::new());
    press_keys(&mut app, "g");
    let total = app.details.as_ref().unwrap().reasons().count();
    let shown = text(&render(&mut app, 80, 24));
    assert!(shown.contains(&format!("1 of {total}")), "{shown}");
}

#[test]
fn x_settles_the_note_on_the_chosen_line_and_opens_it_again_in_the_list() {
    let asked = |app: &App| match &app.asks.last().unwrap().want {
        crate::asker::Want::Daemon(_, request) => match **request {
            Request::SettleNote {
                number, settled, ..
            } => (number, settled),
            ref other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    let mut app = opened(two_notes());
    press_keys(&mut app, "g");
    reads(&mut app);
    press_keys(&mut app, "x");
    assert!(
        app.asks
            .iter()
            .all(|ask| matches!(ask.then, crate::asker::Then::Looked))
    );
    // The first line of the changes for a note is that of the reason.
    press_keys(&mut app, "L");
    shown(&mut app);
    app.event(ratatui::crossterm::event::Event::Key(
        ratatui::crossterm::event::KeyCode::Char('x').into(),
    ));
    assert_eq!(asked(&app), (40, true));

    let settled = LineNote {
        is_settled: true,
        ..line_note(44, ("src/auth/login.rs", 7, Side::New), "Keep the old name")
    };
    let mut app = opened(vec![settled]);
    press_keys(&mut app, "w");
    go_down_to(&mut app, "src/auth/login.rs:7");
    app.event(ratatui::crossterm::event::Event::Key(
        ratatui::crossterm::event::KeyCode::Char('x').into(),
    ));
    assert_eq!(asked(&app), (44, false));
}

#[test]
fn another_task_that_waits_has_its_review_too() {
    let (first, results) = the_spec_twice(Vec::new());
    let second = Task {
        id: id(99),
        ..first.clone()
    };
    let mut app = app(Scheme::Plain, vec![first, second]);
    app.shows_all = false;
    render(&mut app, SIZE.0, SIZE.1);
    open(&mut app, results, &text_like_the_design);
    press_keys(&mut app, "\t");
    assert!(app.reviews());
}
