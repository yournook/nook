//! The history of a task in its details. They protect `docs/terminal-ui/history.md`. How it looks is
//! in the golden files of `fixtures/history.rs`.

use std::time::Duration;

use nook_client::history::Part;
use nook_core::protocol::ByLead;
use nook_core::task::Task;
use nook_core::timeline::{Timeline, What};

use super::{kind, moved, section};
use crate::app::App;
use crate::doc::LineKind;
use crate::fixtures::*;
use crate::reader::{Read, Source};
use crate::theme::Scheme;

const SIZE: (u16, u16) = (80, 24);

/// The rows of the text on a screen where it is below the list.
fn rows(app: &mut App, size: (u16, u16)) -> Vec<String> {
    let screen = screen(app, size);
    let below = screen
        .lines()
        .skip_while(|line| !line.contains("─ every stop and start ─"));
    let rows = below.skip(1).take_while(|line| !line.contains('╰'));
    rows.map(|row| row.split('│').nth(1).unwrap().trim_end().to_owned())
        .collect()
}

/// The details with a long history that was read.
fn with_many() -> App {
    let mut app = history_chosen(Scheme::Plain, SIZE, 30);
    give_history(&mut app, Ok(many_stops(30)));
    screen(&mut app, SIZE);
    app
}

#[test]
fn the_heading_says_how_often_the_task_stopped_and_is_missing_if_it_never_did() {
    let title = |stops, is_added| section(stops, is_added).map(|section| section.title);
    assert_eq!(title(0, false), None);
    assert_eq!(title(1, false).as_deref(), Some("history  stopped 1 time"));
    assert_eq!(title(2, true).as_deref(), Some("history  stopped 2 times"));
    let added = title(0, true);
    assert_eq!(added.as_deref(), Some("history  added by the lead"));
}

/// Its history says why, also if it has never stopped.
#[test]
fn a_task_that_a_lead_added_by_itself_has_a_history_and_one_that_a_person_wanted_has_none() {
    for by_itself in [false, true] {
        let (mut overview, mut results) = has_stopped(0);
        overview.by_lead = Some(Box::new(ByLead {
            lead: of_project("app"),
            label: "app".to_owned(),
            conversation: 1,
            call: "call".to_owned(),
            by_itself,
            reason: None,
            reasons: [].into(),
        }));
        results.details.by_lead.clone_from(&overview.by_lead);
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app, SIZE);
        open(&mut app, results, &named);
        let sections = &app.details.as_ref().unwrap().sections;
        let is_there = { sections.iter() }.any(|it| it.title == "history  added by the lead");
        assert_eq!(is_there, by_itself);
    }
}

/// An older daemon does not count the stops, which is 0 here.
#[test]
fn nothing_asks_for_the_history_unless_its_item_is_chosen() {
    for stops in [0, 2] {
        let (overview, results) = has_stopped(stops);
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app, SIZE);
        open(&mut app, results, &named);
        press_keys(&mut app, "g");
        let mut asked = Vec::new();
        let count = app.details.as_ref().unwrap().items().count();
        for _ in 0..count {
            let title = app
                .details
                .as_ref()
                .unwrap()
                .current()
                .unwrap()
                .title
                .clone();
            if app.wanted().unwrap().source == Some(Source::History) {
                asked.push(title);
            }
            press_keys(&mut app, "j");
        }
        let expected: &[&str] = if stops == 0 {
            &[]
        } else {
            &["every stop and start"]
        };
        assert_eq!(asked, expected);
    }
}

#[test]
fn a_history_that_cannot_be_read_says_why_and_one_that_is_shown_stays() {
    let mut app = history_chosen(Scheme::Plain, SIZE, 1);
    assert_eq!(rows(&mut app, SIZE)[0], " Reading…");
    give_history(&mut app, Err("no daemon".to_owned()));
    assert_eq!(rows(&mut app, SIZE)[0], " Could not read it: no daemon");

    give_history(&mut app, Ok(many_stops(1)));
    let shown = rows(&mut app, SIZE);
    assert!(shown[0].starts_with(" 12:00  ✗ stopped     test: exit code 101"));
    give_history(&mut app, Err("no daemon".to_owned()));
    let old = rows(&mut app, SIZE);
    assert_eq!(old[0], " The last entries can be missing: no daemon");
    assert_eq!(old[1..4], shown[..3]);
    give_history(&mut app, Ok(many_stops(1)));
    assert_eq!(rows(&mut app, SIZE), shown);
}

#[test]
fn an_answer_that_comes_after_another_item_or_task_was_chosen_is_not_shown() {
    let late = |app: &mut App, reading| {
        let history = Ok(many_stops(1));
        app.read(Read::History { reading, history });
    };
    let mut app = history_chosen(Scheme::Plain, SIZE, 1);
    let first = app.wanted().unwrap().reading;
    press_keys(&mut app, "j");
    let before = screen(&mut app, SIZE);
    assert!(before.contains("Reading…"), "{before}");
    late(&mut app, first);
    assert_eq!(screen(&mut app, SIZE), before);
    // The same item is read anew.
    press_keys(&mut app, "k");
    let second = app.wanted().unwrap().reading;
    late(&mut app, first);
    assert_eq!(rows(&mut app, SIZE)[0], " Reading…");

    let (overview, mut results) = has_stopped(1);
    let other = Task {
        id: id(25),
        ..overview.clone()
    };
    results.details.task = other.clone().into();
    press_keys(&mut app, "q");
    put(&mut app, other);
    app.spaces.shown_mut().select(id(25));
    open(&mut app, results, &named);
    go_down_to(&mut app, "every stop and start");
    for reading in [first, second] {
        late(&mut app, reading);
        assert_eq!(rows(&mut app, SIZE)[0], " Reading…");
    }
    give_history(&mut app, Ok(many_stops(1)));
    assert!(rows(&mut app, SIZE)[0].contains("✗ stopped"));
}

#[test]
fn who_reads_an_entry_stays_at_it_and_who_is_at_the_end_sees_a_new_one() {
    // One more entry, for which the oldest one is not shown anymore.
    let mut longer = many_stops(30);
    longer.entries.remove(0);
    longer.left_out = 1;
    let mut new = longer.entries[0].clone();
    (new.at, new.what) = (now(), What::Merged);
    new.reason = None;
    longer.entries.push(new);

    let mut app = with_many();
    assert_eq!(rows(&mut app, SIZE)[4], " 12:01  ↻ rechecked   by you");
    give_history(&mut app, Ok(longer.clone()));
    assert_eq!(rows(&mut app, SIZE)[4], " 13:00  ✓ merged");

    let mut app = with_many();
    press_keys(&mut app, "lkkkkk");
    let before = rows(&mut app, SIZE);
    for history in [many_stops(30), longer] {
        give_history(&mut app, Ok(history));
        assert_eq!(rows(&mut app, SIZE), before);
    }
}

#[test]
fn a_terminal_of_another_width_shows_the_same_entry_with_its_reason_beside_or_below() {
    let mut app = with_many();
    // Up to a line that begins an entry.
    press_keys(&mut app, "l");
    while !rows(&mut app, SIZE)[0].contains("↻ rechecked   by you") {
        press_keys(&mut app, "k");
    }
    let time = rows(&mut app, SIZE)[0][..6].to_owned();
    let narrow = rows(&mut app, (60, 24));
    assert_eq!(narrow[0], format!("{time}  ↻ rechecked"));
    assert_eq!(narrow[1], "        by you");
    // One column more is enough to have it beside.
    let wide = rows(&mut app, (61, 24));
    assert_eq!(wide[0], format!("{time}  ↻ rechecked   by you"));

    press_keys(&mut app, "G");
    assert_eq!(rows(&mut app, SIZE)[4], " 12:01  ↻ rechecked   by you");
    assert_eq!(rows(&mut app, (60, 24))[4], "        by you");
}

#[test]
fn the_day_is_named_once_it_is_over() {
    let mut app = history_chosen(Scheme::Plain, SIZE, 1);
    give_history(&mut app, Ok(many_stops(1)));
    let at = |app: &mut App, hours| {
        let later = now() + Duration::from_hours(hours);
        text(render_at(app, later, SIZE).backend().buffer())
    };
    // It is 13:00 there now.
    assert!(!at(&mut app, 10).contains("Jan 15"));
    assert!(at(&mut app, 11).contains("│ Jan 15 "));
}

#[test]
fn a_history_without_an_entry_says_so() {
    let mut app = history_chosen(Scheme::Plain, SIZE, 1);
    give_history(&mut app, Ok(Timeline::default()));
    assert_eq!(rows(&mut app, SIZE)[0], " task 24 has never stopped");
}

#[test]
fn what_went_wrong_and_what_waits_have_a_color() {
    for (part, expected) in [
        (Part::Heading, LineKind::Quiet),
        (Part::Told, LineKind::Quiet),
        (Part::Entry('✗'), LineKind::Failure),
        (Part::Entry('‖'), LineKind::Waits),
        (Part::Entry('?'), LineKind::Waits),
        (Part::Entry('!'), LineKind::Waits),
        (Part::Entry('✓'), LineKind::Plain),
        (Part::Entry('↻'), LineKind::Plain),
    ] {
        assert_eq!(kind(part), expected, "{part:?}");
    }
}

#[test]
fn a_line_is_found_again_by_its_entry() {
    let before = [3, 4, 4, 4, 5];
    let place = |after: &[usize]| [0, 1, 2, 3, 4].map(|line| moved(&before, after, line));
    assert_eq!(place(&before), [0, 1, 2, 3, 4]);
    assert_eq!(place(&[4, 4, 4, 5, 6]), [0, 0, 1, 2, 3]);
    // The reason of an entry needs fewer lines, and more.
    assert_eq!(place(&[3, 4, 4, 5]), [0, 1, 2, 2, 3]);
    assert_eq!(place(&[3, 3, 4, 4, 4, 4, 5]), [0, 2, 3, 4, 6]);
}
