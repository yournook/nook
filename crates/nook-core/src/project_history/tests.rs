//! What the history of a project says. They protect `docs/project-history.md`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{MOST, ProjectEntry, ProjectHistory, ProjectWhat, RetryStops};
use crate::retry_stop::RetryStop;
use crate::stop::{Stop, StoppedBy};
use crate::task::TaskId;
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

fn retry_stop(minute: u64) -> RetryStop {
    RetryStop {
        task: TaskId::new(7).unwrap(),
        at: at(minute),
    }
}

#[test]
fn every_entry_says_who_did_what_and_why() {
    let mut retries = RetryStops::default();
    retries.take(None, Some(retry_stop(5)), at(5));
    retries.take(Some(retry_stop(5)), None, at(6));
    let entries = [
        stopped(StoppedBy::User, None, 1),
        stopped(StoppedBy::User, Some("the disk\n is\tfull"), 2),
        stopped(StoppedBy::Nook, Some("a hook"), 3),
        ProjectEntry::started(at(4)),
    ];
    let entries = entries.into_iter().chain(retries.0);
    let entries = entries.chain([ProjectEntry::unreadable(at(7), "EOF")]);
    let shown = entries.map(|it| {
        let reason = it.reason.clone().unwrap();
        let minute = it.at.duration_since(UNIX_EPOCH).unwrap().as_secs() / 60;
        let task = it.task.map(TaskId::get);
        (minute, it.sign(), it.word(), it.by, reason, task)
    });
    let failed = "stopped by Nook: 5 failed in a row, the last one in task 7";
    let (user, nook) = (Some(By::User), Some(By::Nook));
    let expected = [
        (1, '‖', "stopped", user, "by you", None),
        (2, '‖', "stopped", user, "by you: the disk is full", None),
        (3, '✗', "stopped", nook, "by Nook: a hook", None),
        (4, '↻', "started", user, "by you", None),
        (5, '✗', "retries", nook, failed, Some(7)),
        (6, '↻', "retries", user, "allowed again by you", None),
        (
            7,
            '?',
            "unreadable",
            None,
            "a stop of the project: EOF",
            None,
        ),
    ];
    let expected = expected.map(|(minute, sign, word, by, reason, task)| {
        (minute, sign, word, by, reason.to_owned(), task)
    });
    assert_eq!(shown.collect::<Vec<_>>(), expected);
}

#[test]
fn a_long_reason_is_cut() {
    let entry = stopped(StoppedBy::User, Some(&"a".repeat(2000)), 1);
    let reason = entry.reason.unwrap();
    assert_eq!(reason.chars().count(), 501);
    assert!(reason.starts_with("by you: aaa") && reason.ends_with("a…"));
}

#[test]
fn the_retries_are_noted_only_when_their_stop_changes() {
    let mut retries = RetryStops::default();
    retries.take(None, None, at(1));
    let stop = Some(retry_stop(2));
    retries.take(None, stop, at(2));
    retries.take(stop, stop, at(3));
    retries.take(stop, None, at(4));
    retries.take(None, None, at(5));
    let whats: Vec<_> = retries.0.iter().map(|entry| entry.what).collect();
    let expected = [ProjectWhat::RetriesStopped, ProjectWhat::RetriesAllowed];
    assert_eq!(whats, expected);
}

/// The minutes of the history of stops and of retries at these minutes.
fn merged(stops: &[u64], retries: &[u64]) -> Vec<(ProjectWhat, u64)> {
    let stops = { stops.iter() }.map(|&minute| ProjectEntry::started(at(minute)));
    let mut allowed = RetryStops::default();
    for &minute in retries {
        allowed.take(Some(retry_stop(0)), None, at(minute));
    }
    let entries = ProjectHistory::of(0, stops.collect(), allowed).entries;
    let minute = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs() / 60;
    let shown = entries.iter().map(|it| (it.what, minute(it.at)));
    shown.collect()
}

#[test]
fn both_kinds_are_in_one_order_and_each_keeps_its_own() {
    use ProjectWhat::{RetriesAllowed, Started};

    assert_eq!(merged(&[], &[]), []);
    assert_eq!(merged(&[], &[1]), [(RetriesAllowed, 1)]);
    assert_eq!(
        merged(&[2, 5], &[1, 2, 3, 6]),
        [
            (RetriesAllowed, 1),
            (Started, 2),
            (RetriesAllowed, 2),
            (RetriesAllowed, 3),
            (Started, 5),
            (RetriesAllowed, 6),
        ]
    );
    // The clock was set back after minute 9.
    assert_eq!(
        merged(&[9, 3], &[4]),
        [(RetriesAllowed, 4), (Started, 9), (Started, 3)]
    );
}

#[test]
fn only_the_last_entries_are_there_and_the_others_are_counted() {
    let history = |count: u64| {
        let stops = (0..count).map(|minute| ProjectEntry::started(at(minute)));
        ProjectHistory::of(3, stops.collect(), RetryStops::default())
    };
    let most = u64::try_from(MOST).unwrap();
    let all = history(most);
    assert_eq!((all.left_out, all.entries.len()), (3, MOST));
    let cut = history(most + 2);
    assert_eq!((cut.left_out, cut.entries.len()), (5, MOST));
    assert_eq!(cut.entries[0].at, at(2));
}
