use nook_protocol::event::{SignalKind, Subject};
use nook_protocol::line_note::{LineNote, LinePlace, Side};
use nook_protocol::task::Task;

use super::*;
use crate::app::App;
use crate::reader::Results;
use crate::theme::Scheme;

const SPEC: &str = "docs/spec/auth.md";

pub(crate) fn line_note(number: u64, place: (&str, u32, Side), text: &str) -> LineNote {
    let (path, line, side) = place;
    LineNote {
        number,
        place: LinePlace {
            path: path.to_owned(),
            line,
            side,
        },
        code: "After 10 failed attempts in a minute, further attempts are refused for a minute."
            .to_owned(),
        commit: match side {
            Side::Old => "ba5e",
            Side::New => "c0de",
        }
        .to_owned(),
        run: 1,
        text: text.to_owned(),
        is_settled: false,
        is_gone: false,
    }
}

/// Two reasons are about the same file, at different lines of it.
pub(crate) fn the_spec_twice(notes: Vec<LineNote>) -> (Task, Results) {
    let (mut tasks, mut results) = like_the_design();
    let mut overview = by_id(&mut tasks, 18).clone();
    let risky = Subject::File {
        path: SPEC.to_owned(),
        line: Some(24),
    };
    let detail = format!("the risk is high because {SPEC} changed (It is about logins)");
    let risk = signal(SignalKind::HighRisk, Some(risky), &detail);
    results.details.signals.insert(2, risk);
    overview.line_notes.clone_from(&notes);
    results.details.line_notes = notes;
    (overview, results)
}

/// The details as the person opens them.
pub(crate) fn review(scheme: Scheme, size: (u16, u16), notes: Vec<LineNote>) -> App {
    let (overview, results) = the_spec_twice(notes);
    let mut app = app(scheme, vec![overview]);
    app.shows_all = false;
    render(&mut app, size.0, size.1);
    open(&mut app, results, &text_like_the_design);
    render(&mut app, size.0, size.1);
    app
}

pub(crate) fn two_notes() -> Vec<LineNote> {
    vec![
        line_note(40, (SPEC, 20, Side::New), "5, as in the contract"),
        line_note(41, ("src/auth/login.rs", 7, Side::New), "Keep the old name"),
    ]
}

pub(crate) fn review_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let with = |notes, keys: &str| {
        let mut app = review(scheme, size, notes);
        press_keys(&mut app, keys);
        app
    };
    let mut last = with(Vec::new(), "");
    for _ in 0..5 {
        press_keys(&mut last, "\n");
        app_reads(&mut last, size);
    }
    let settled = LineNote {
        is_settled: true,
        ..line_note(42, (SPEC, 24, Side::New), "Is that one still right?")
    };
    let gone = LineNote {
        is_gone: true,
        ..line_note(43, (SPEC, 11, Side::New), "Why not 15?")
    };
    let mut all = two_notes();
    all.extend([settled, gone]);
    let mut listed = with(all, "w");
    go_down_to(&mut listed, "src/auth/login.rs:7");
    app_reads(&mut listed, size);
    vec![
        ("review", with(Vec::new(), "")),
        ("review-last", last),
        ("review-line", with(Vec::new(), "Lj")),
        ("review-note", with(Vec::new(), "L\n5, as in the contract")),
        ("review-notes", with(two_notes(), "L")),
        ("review-reject", with(two_notes(), "r")),
        ("details-notes-on-lines", listed),
    ]
}

/// As the program does once the choice has settled.
fn app_reads(app: &mut App, size: (u16, u16)) {
    app.settle_details();
    answer(app, &text_like_the_design);
    render(app, size.0, size.1);
}

#[test]
fn the_review_has_what_a_decision_needs_and_the_notes_are_on_their_lines() {
    crate::golden::golden_screens(review_screens);
}
