use nook_protocol::event::Verdict;
use nook_protocol::line_note::{LineNote, Side};
use nook_protocol::protocol::Request;

use ratatui::crossterm::event::KeyCode;

use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::form::tests::{nothing_sent, only_request};
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);
const SPEC: &str = "docs/spec/auth.md";

fn at_the_spec(notes: Vec<LineNote>) -> App {
    let mut app = review(Scheme::Plain, SIZE, notes);
    press_keys(&mut app, "g");
    app.settle_details();
    answer(&mut app, &text_like_the_design);
    shown(&mut app);
    app
}

fn shown(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

fn sent(app: &mut App) -> (u32, Side, String) {
    match only_request(app).2 {
        Request::NoteLine {
            place, text, run, ..
        } => {
            assert_eq!((place.path.as_str(), run), (SPEC, Some(1)));
            (place.line, place.side, text)
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_note_goes_to_the_line_that_was_chosen() {
    let mut app = at_the_spec(Vec::new());
    press_keys(&mut app, "L\n");
    assert!(shown(&mut app).contains("Note on docs/spec/auth.md:20"));
    press_keys(&mut app, "\n");
    let empty = shown(&mut app);
    assert!(empty.contains("Nothing is written yet."), "{empty}");
    nothing_sent(&mut app);
    press_keys(&mut app, "  5, as in the contract ");
    press(&mut app, KeyCode::Enter);
    let note = (20, Side::New, "5, as in the contract".to_owned());
    assert_eq!(sent(&mut app), note);

    // The line above it was removed.
    let mut app = at_the_spec(Vec::new());
    press_keys(&mut app, "Lk\nWhy?");
    press(&mut app, KeyCode::Enter);
    assert_eq!(sent(&mut app), (20, Side::Old, "Why?".to_owned()));
}

#[test]
fn the_note_that_is_there_is_changed_or_taken_away() {
    let mut app = at_the_spec(two_notes());
    press_keys(&mut app, "L\n!");
    let now = shown(&mut app);
    assert!(now.contains("Without a text, it is taken"), "{now}");
    press(&mut app, KeyCode::Enter);
    assert_eq!(sent(&mut app).2, "5, as in the contract!");

    let mut app = at_the_spec(two_notes());
    press_keys(&mut app, "L\n\u{15}");
    press(&mut app, KeyCode::Enter);
    assert_eq!(sent(&mut app).2, "");
}

#[test]
fn a_log_has_no_line_for_a_note() {
    let mut app = review(Scheme::Plain, SIZE, Vec::new());
    let is_a_log = |app: &App| {
        let source = app.wanted().and_then(|wanted| wanted.source);
        matches!(source, Some(crate::reader::Source::Log { .. }))
    };
    press_keys(&mut app, "g");
    for _ in 0..8 {
        app.settle_details();
        if is_a_log(&app) {
            break;
        }
        press_keys(&mut app, "j");
    }
    assert!(is_a_log(&app), "a reason is about a log");
    answer(&mut app, &text_like_the_design);
    shown(&mut app);
    press_keys(&mut app, "L");
    let says = "A note is for a line of a change. Choose a file that changed first.";
    assert!(matches!(&app.bottom, Bottom::Wrong(why) if why == says));
}

/// See `docs/task-model.md#notes-on-lines`.
#[test]
fn notes_are_reason_enough_and_scroll_until_something_is_written() {
    let note = |number: u64| {
        let line = u32::try_from(number).unwrap();
        line_note(number, (SPEC, line, Side::New), &format!("Note {number}."))
    };
    let mut app = at_the_spec((1..=40).map(note).collect());
    press_keys(&mut app, "r");
    let first = shown(&mut app);
    assert!(first.contains("40 notes on lines go along:"), "{first}");
    for _ in 0..3 {
        press(&mut app, KeyCode::Down);
    }
    let scrolled = shown(&mut app);
    assert_ne!(scrolled, first);
    press_keys(&mut app, "a");
    let written = shown(&mut app);
    press(&mut app, KeyCode::Down);
    assert_eq!(shown(&mut app), written);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::DecideTask {
            verdict: Verdict::Rejected { reason },
            ..
        } => assert_eq!(reason, ""),
        other => panic!("{other:?}"),
    }
}
