//! What the history of a project says. They protect `docs/project-history.md`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{MOST, ProjectEntry, ProjectHistory};
use crate::stop::{Stop, StoppedBy};
use crate::timeline::By;

fn at(minute: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_mins(minute)
}

fn stopped(by: StoppedBy, reason: Option<&str>, minute: u64) -> ProjectEntry {
    ProjectEntry::stopped(&Stop {
        by,
        reason: reason.map(str::to_owned),
        at: at(minute),
    })
}

#[test]
fn every_entry_says_who_did_what_and_why() {
    let entries = [
        stopped(StoppedBy::User, None, 1),
        stopped(StoppedBy::User, Some("the disk\n is\tfull"), 2),
        stopped(StoppedBy::Nook, Some("a hook"), 3),
        ProjectEntry::started(at(4)),
        ProjectEntry::unreadable(at(5), "EOF"),
    ];
    let shown = entries.map(|it| {
        let reason = it.reason.clone().unwrap();
        let minute = it.at.duration_since(UNIX_EPOCH).unwrap().as_secs() / 60;
        (minute, it.sign(), it.word(), it.by, reason)
    });
    let (user, nook) = (Some(By::User), Some(By::Nook));
    let expected = [
        (1, '‖', "stopped", user, "by you"),
        (2, '‖', "stopped", user, "by you: the disk is full"),
        (3, '✗', "stopped", nook, "by Nook: a hook"),
        (4, '↻', "started", user, "by you"),
        (5, '?', "unreadable", None, "a stop of the project: EOF"),
    ];
    let expected = expected
        .map(|(minute, sign, word, by, reason)| (minute, sign, word, by, reason.to_owned()));
    assert_eq!(shown, expected);
}

#[test]
fn a_long_reason_is_cut() {
    let entry = stopped(StoppedBy::User, Some(&"a".repeat(2000)), 1);
    let reason = entry.reason.unwrap();
    assert_eq!(reason.chars().count(), 501);
    assert!(reason.starts_with("by you: aaa") && reason.ends_with("a…"));
}

#[test]
fn only_the_last_entries_are_there_and_the_others_are_counted() {
    let history = |count: u64| {
        let stops = (0..count).map(|minute| ProjectEntry::started(at(minute)));
        ProjectHistory::of(3, stops.collect())
    };
    let most = u64::try_from(MOST).unwrap();
    let all = history(most);
    assert_eq!((all.left_out, all.entries.len()), (3, MOST));
    let cut = history(most + 2);
    assert_eq!((cut.left_out, cut.entries.len()), (5, MOST));
    assert_eq!(cut.entries[0].at, at(2));
}
