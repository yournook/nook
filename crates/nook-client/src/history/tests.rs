//! The text of a history. They protect `docs/terminal-ui/history.md`. The tests of `nook task
//! history` have more.

use std::time::{Duration, SystemTime};

use nook_protocol::task::TaskId;
use nook_protocol::timeline::{self, Timeline, What};

use super::{Line, Part, Room, of_task};
use crate::clock::tests::friday;

/// So many hours before now, which is 08:00.
fn ago(hours: u64) -> SystemTime {
    friday().at - Duration::from_hours(hours)
}

/// A screen finds the place of the user again with it, once there are more entries.
#[test]
fn each_line_knows_its_entry_and_what_it_is() {
    let entry = |hours, what, told: Option<&str>| timeline::Entry {
        at: ago(hours),
        run: 1,
        what,
        by: None,
        reason: Some("one two".to_owned()),
        told: told.map(str::to_owned),
    };
    let history = Timeline {
        stops: 1,
        left_out: 5,
        entries: vec![
            entry(3, What::Stopped, None),
            entry(2, What::Retried, Some("three")),
        ],
    };
    let room = Room {
        columns: Some(24),
        is_narrow: false,
    };
    let lines = of_task(TaskId::new(24).unwrap(), &history, friday(), room);
    let older = "older entries that are not shown: 5";
    let expected = [
        (5, Part::Heading, 0, older),
        (5, Part::Entry('✗'), 21, "05:00  ✗ stopped     one"),
        (5, Part::Entry('✗'), 21, "                     two"),
        (6, Part::Entry('↻'), 21, "06:00  ↻ retried     one"),
        (6, Part::Entry('↻'), 21, "                     two"),
        (6, Part::Told, 13, "       told: three"),
    ];
    let line = |(entry, part, indent, text): (_, _, _, &str)| Line {
        entry,
        part,
        indent,
        text: text.to_owned(),
    };
    assert_eq!(lines, expected.map(line));

    // A screen breaks the lines itself.
    let room = Room {
        columns: None,
        is_narrow: true,
    };
    let lines = of_task(TaskId::new(24).unwrap(), &history, friday(), room);
    let expected = [
        (5, Part::Heading, 0, older),
        (5, Part::Entry('✗'), 0, "05:00  ✗ stopped"),
        (5, Part::Entry('✗'), 7, "       one two"),
        (6, Part::Entry('↻'), 0, "06:00  ↻ retried"),
        (6, Part::Entry('↻'), 7, "       one two"),
        (6, Part::Told, 13, "       told: three"),
    ];
    assert_eq!(lines, expected.map(line));
}

#[test]
fn a_line_may_be_as_wide_as_the_columns_and_no_wider() {
    let at = |columns| super::broken("- ", "one two", Some(columns));

    assert_eq!(at("- one two".len()), ["- one two"]);
    assert_eq!(at("- one two".len() - 1), ["- one", "  two"]);
}
