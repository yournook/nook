//! The text of a history. They protect `docs/project-history.md#what-the-command-shows` and
//! `docs/terminal-ui/history.md`. The tests of `nook task history` have more about a task.

use std::time::{Duration, SystemTime};

use nook_core::project_history::{ProjectEntry, ProjectHistory, ProjectWhat};
use nook_core::task::TaskId;
use nook_core::timeline::{self, By, Timeline, What};

use super::{Line, Part, Room, of_project, of_task};
use crate::clock::tests::friday;

const WIDE: Room = Room {
    columns: None,
    is_narrow: false,
};

/// So many hours before now, which is 08:00.
fn ago(hours: u64) -> SystemTime {
    friday().at - Duration::from_hours(hours)
}

fn entry(hours: u64, what: ProjectWhat, by: By, reason: &str) -> ProjectEntry {
    ProjectEntry {
        at: ago(hours),
        what,
        by: Some(by),
        reason: Some(reason.to_owned()),
        task: None,
    }
}

fn texts(lines: Vec<Line>) -> Vec<String> {
    lines.into_iter().map(|line| line.text).collect()
}

fn project(entries: Vec<ProjectEntry>, left_out: usize, room: Room) -> Vec<String> {
    let history = ProjectHistory { left_out, entries };
    texts(of_project("Shop", &history, friday(), room))
}

#[test]
fn a_project_shows_each_stop_and_start() {
    let entries = || {
        vec![
            entry(
                30,
                ProjectWhat::Stopped,
                By::User,
                "by you: the disk is full",
            ),
            entry(4, ProjectWhat::Started, By::User, "by you"),
            entry(
                3,
                ProjectWhat::RetriesStopped,
                By::Nook,
                "stopped by Nook: 5",
            ),
            entry(2, ProjectWhat::RetriesAllowed, By::User, "allowed again"),
            entry(1, ProjectWhat::Stopped, By::Nook, "by Nook: a hook"),
        ]
    };
    let expected = [
        "Jan 14",
        "02:00  ‖ stopped     by you: the disk is full",
        "Jan 15",
        "04:00  ↻ started     by you",
        "05:00  ✗ retries     stopped by Nook: 5",
        "06:00  ↻ retries     allowed again",
        "07:00  ✗ stopped     by Nook: a hook",
    ];
    assert_eq!(project(entries(), 0, WIDE), expected);

    let narrow = Room {
        columns: Some(23),
        is_narrow: true,
    };
    let first = entries().drain(..1).collect();
    let expected = [
        "older entries that are not shown: 3",
        "Jan 14",
        "02:00  ‖ stopped",
        "       by you: the disk",
        "       is full",
    ];
    assert_eq!(project(first, 3, narrow), expected);
}

/// It says no more than what is known, because an earlier version kept no stop.
#[test]
fn a_project_without_an_entry_says_that_no_stop_is_known() {
    let says = "no stop of the project \"Shop\" is known";
    assert_eq!(project(Vec::new(), 0, WIDE), [says]);
    let history = ProjectHistory::default();
    let lines = of_project("a\u{1b}b", &history, friday(), WIDE);
    let says = "no stop of the project \"a\\u{1b}b\" is known";
    assert_eq!(texts(lines), [says]);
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
