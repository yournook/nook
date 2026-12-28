//! Every stop and start of a task, in its details.

use nook_client::clock::TimeZone;
use nook_core::config::OnFail;
use nook_core::timeline::{By, Entry, Timeline, What};

use super::*;
use crate::app::App;
use crate::reader::{Read, Results, Source};
use crate::theme::Scheme;

/// An entry that is so many minutes old.
pub(crate) fn past(minutes: u64, what: What, reason: Option<&str>) -> Entry {
    let by = match what {
        What::Retried => Some(By::Nook),
        What::Approved => Some(By::User),
        _ => None,
    };
    Entry {
        at: now() - Duration::from_mins(minutes),
        run: 1,
        what,
        by,
        reason: reason.map(str::to_owned),
        told: (what == What::Retried).then(|| "the log of the gate".to_owned()),
    }
}

/// A task that Nook retried twice and resumed after the limit of its plan, and that the user
/// approved then. It is 13:00 where the user is.
fn retried_twice() -> Timeline {
    Timeline {
        stops: 3,
        left_out: 0,
        entries: vec![
            past(209, What::Stopped, Some("test: exit code 101")),
            past(208, What::Retried, Some("by itself, 1 of 2")),
            past(
                199,
                What::Stopped,
                Some("test: exit code 101, lint: exit code 1"),
            ),
            past(198, What::Retried, Some("by itself, 2 of 2")),
            past(190, What::Paused, Some("limit of the plan")),
            past(60, What::WentOn, Some("the limit is over")),
            past(19, What::GatesPassed, None),
            past(5, What::Approved, Some("by you")),
        ],
    }
}

/// So many stops, each with a retry by the user, one an hour and the last one an hour ago, with a
/// reason that needs several lines.
pub(crate) fn many_stops(stops: u32) -> Timeline {
    let reason =
        "test: exit code 101, lint: exit code 1, end to end on Linux: did not finish in 45m";
    let of_stop = |ago: u32| {
        let minutes = u64::from(ago) * 60;
        [
            past(minutes, What::Stopped, Some(reason)),
            past(minutes - 1, What::Rechecked, Some("by you")),
        ]
    };
    Timeline {
        stops,
        left_out: 0,
        entries: (1..=stops).rev().flat_map(of_stop).collect(),
    }
}

/// A task that passed, and its results, which count so many stops.
pub(crate) fn has_stopped(stops: u32) -> (Task, Results) {
    let overview = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..task(24, TaskState::Passed, "approved by the user", 300)
    };
    let files = [("src/limit.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Add the limit"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    results.details.stops = stops;
    (overview, results)
}

/// The details of that task with the history chosen, which was not read yet.
pub(crate) fn history_chosen(scheme: Scheme, size: (u16, u16), stops: u32) -> App {
    let (overview, results) = has_stopped(stops);
    let mut app = app(scheme, vec![overview]);
    app.zone = TimeZone::posix("<+05>-5").unwrap();
    render(&mut app, size.0, size.1);
    open(&mut app, results, &named);
    go_down_to(&mut app, "every stop and start");
    app
}

/// Does what the reader does for the history.
pub(crate) fn give_history(app: &mut App, history: Result<Timeline, String>) {
    let wanted = app.wanted().expect("the details are open");
    assert_eq!(wanted.source, Some(Source::History));
    let reading = wanted.reading;
    app.read(Read::History { reading, history });
}

pub(crate) fn history_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let with = |history: Timeline, keys| {
        let mut app = history_chosen(scheme, size, history.stops);
        give_history(&mut app, Ok(history));
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    vec![
        ("history", with(retried_twice(), "")),
        ("history-long", with(many_stops(30), "lkkk")),
    ]
}

/// The third size is one where the reason of an entry goes to the next line.
#[test]
fn the_history_has_every_stop_and_start_in_a_wide_and_in_a_narrow_terminal() {
    crate::golden::golden_screens(&crate::golden::TWO, history_screens);
    let narrow = (60, 24);
    for at in 0..history_screens(Scheme::Dark, narrow).len() {
        let screen = || history_screens(Scheme::Dark, narrow).swap_remove(at);
        crate::golden::golden_of(screen().0, &crate::golden::TWO, narrow, || screen().1);
    }
}
