//! What `nook task history` prints of a history. They protect
//! `docs/task-history.md#what-the-command-shows`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_client::clock::{Now, TimeZone};
use nook_client::history::of_task;
use nook_core::records::task::TaskId;
use nook_core::records::timeline::{Entry, Timeline, What};

use crate::history::{joined, room};

static UTC: TimeZone = TimeZone::UTC;

/// What the command prints in a terminal of `width`.
fn text(id: TaskId, history: &Timeline, now: Now<'_>, width: Option<usize>) -> String {
    joined(&of_task(id, history, now, room(width)))
}

/// 2027-01-15 in UTC, at this time of day.
fn at(hour: u64, minute: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_mins((20_833 * 24 + hour) * 60 + minute)
}

fn entry(at: SystemTime, what: What, reason: Option<&str>, told: Option<&str>) -> Entry {
    Entry {
        at,
        run: 1,
        what,
        by: None,
        reason: reason.map(str::to_owned),
        told: told.map(str::to_owned),
    }
}

/// The text of `entries` on 2027-01-15, in a terminal of `width`.
fn shown(entries: Vec<Entry>, width: Option<usize>) -> String {
    let history = Timeline {
        stops: 0,
        left_out: 0,
        entries,
    };
    text(id(), &history, now(), width)
}

fn id() -> TaskId {
    TaskId::new(24).unwrap()
}

fn now() -> Now<'static> {
    Now {
        at: at(13, 0),
        zone: &UTC,
    }
}

fn agreed() -> Vec<Entry> {
    let told = Some("the log of the gate");
    vec![
        entry(at(9, 31), What::Stopped, Some("test: exit code 101"), None),
        entry(at(9, 32), What::Retried, Some("by itself, 1 of 2"), told),
        entry(at(9, 50), What::Paused, Some("limit of the plan"), None),
        entry(at(12, 0), What::WentOn, Some("the limit is over"), None),
        entry(at(12, 41), What::GatesPassed, None, None),
        entry(at(12, 55), What::Approved, Some("by you"), None),
    ]
}

#[test]
fn it_is_the_text_that_was_agreed() {
    let expected = "\
09:31  ✗ stopped     test: exit code 101
09:32  ↻ retried     by itself, 1 of 2
       told: the log of the gate
09:50  ‖ stopped     limit of the plan
12:00  ↻ went on     the limit is over
12:41  ✓ gates passed
12:55  ✓ approved    by you
";
    for width in [None, Some(61), Some(200)] {
        assert_eq!(shown(agreed(), width), expected, "{width:?}");
    }
}

#[test]
fn at_60_columns_the_reason_is_on_the_next_line() {
    let expected = "\
09:31  ✗ stopped
       test: exit code 101
09:32  ↻ retried
       by itself, 1 of 2
       told: the log of the gate
09:50  ‖ stopped
       limit of the plan
12:00  ↻ went on
       the limit is over
12:41  ✓ gates passed
12:55  ✓ approved
       by you
";
    for width in [40, 60] {
        assert_eq!(shown(agreed(), Some(width)), expected, "{width}");
    }
}

#[test]
fn a_long_reason_is_broken_between_words_and_never_cut() {
    let reason = "lint: exit code 1, test: exit code 101, mutants: did not finish in 45m";
    let one = || vec![entry(at(9, 0), What::Stopped, Some(reason), Some(reason))];
    let narrow = "\
09:00  ✗ stopped
       lint: exit code 1, test:
       exit code 101, mutants:
       did not finish in 45m
       told: lint: exit code 1,
             test: exit code
             101, mutants: did
             not finish in 45m
";
    assert_eq!(shown(one(), Some(31)), narrow);
    let wide = "\
09:00  ✗ stopped     lint: exit code 1, test: exit code 101, mutants: did
                     not finish in 45m
       told: lint: exit code 1, test: exit code 101, mutants: did not finish
             in 45m
";
    assert_eq!(shown(one(), Some(76)), wide);
    // A pipe has no width.
    assert_eq!(shown(one(), None).lines().count(), 2);
}

#[test]
fn a_wide_character_takes_two_columns() {
    let one = |width| {
        shown(
            vec![entry(at(9, 0), What::Stopped, Some("名前 名前"), None)],
            Some(width),
        )
    };
    assert_eq!(one(16), "09:00  ✗ stopped\n       名前 名前\n");
    assert_eq!(one(15), "09:00  ✗ stopped\n       名前\n       名前\n");
}

#[test]
fn a_day_is_named_if_it_is_not_today_and_when_it_changes() {
    let day = Duration::from_hours(24);
    let entries = vec![
        entry(at(23, 0) - day * 20, What::Stopped, None, None),
        entry(at(9, 0) - day, What::Retried, None, None),
        entry(at(9, 5) - day, What::Stopped, None, None),
        entry(at(0, 5), What::Retried, None, None),
    ];
    let expected = "\
Dec 26, 2026
23:00  ✗ stopped
Jan 14
09:00  ↻ retried
09:05  ✗ stopped
Jan 15
00:05  ↻ retried
";
    assert_eq!(shown(entries, None), expected);
}

#[test]
fn a_time_that_no_calendar_has_is_said() {
    let far = at(0, 0) + Duration::from_hours(24 * 4_000_000);
    let entries = vec![entry(far, What::Stopped, None, None)];
    assert_eq!(
        shown(entries, None),
        "on an unknown day\n--:--  ✗ stopped\n"
    );
}

#[test]
fn it_names_how_many_entries_are_left_out() {
    let history = Timeline {
        stops: 9,
        left_out: 1,
        entries: vec![entry(at(9, 0), What::Merged, None, None)],
    };
    let expected = "older entries that are not shown: 1\n09:00  ✓ merged\n";
    assert_eq!(text(id(), &history, now(), None), expected);
}

#[test]
fn a_task_without_an_entry_has_never_stopped() {
    assert_eq!(shown(Vec::new(), None), "task 24 has never stopped\n");
}

#[test]
fn an_escape_sequence_cannot_reach_the_terminal() {
    let entries = vec![entry(
        at(9, 0),
        What::Stopped,
        Some("a\u{1b}[31m\u{202e}b"),
        None,
    )];
    let expected = "09:00  ✗ stopped     a\\u{1b}[31m\\u{202e}b\n";
    assert_eq!(shown(entries, None), expected);
}
