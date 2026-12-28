//! What is kept of the stops of a project. They protect
//! `docs/project-history.md#what-is-kept`.

use crate::project_history::{MOST, ProjectHistory};
use crate::retry_stop::FAILURES_IN_A_ROW;
use crate::stop::StoppedBy::{self, Nook, User};
use crate::store::EventStore;
use crate::store::fixture::{Fixture, change, created};
use crate::task::TaskState::{Failed, Preparing};

fn stop(store: &mut EventStore, by: StoppedBy, reason: &str) {
    store.stop_project(by, Some(reason.to_owned())).unwrap();
}

/// Each entry in short, as another daemon reads it.
fn shown(fixture: &Fixture) -> Vec<String> {
    let entries = fixture.open().project_history().unwrap().entries;
    let shown = entries.into_iter().map(|entry| {
        let (sign, word) = (entry.sign(), entry.word());
        format!("{sign} {word}: {}", entry.reason.unwrap())
    });
    shown.collect()
}

/// Lets the writes of a table fail, as on a full disk.
fn refuse(store: &EventStore, name: &str, when: &str) {
    let sql = format!(
        "CREATE TRIGGER {name} BEFORE {when}
         BEGIN SELECT RAISE(ABORT, 'refused by the test'); END"
    );
    store.conn().execute_batch(&sql).unwrap();
}

#[test]
fn a_project_that_was_never_stopped_has_no_history_and_gets_no_table() {
    let fixture = Fixture::new();
    // The first one refuses each write, because the project has no database yet.
    let without = EventStore::open(&fixture.nook, &fixture.project).unwrap();
    for mut store in [without, fixture.open()] {
        store.start_project().unwrap();
        assert_eq!(store.project_history().unwrap(), ProjectHistory::default());
        let sql = "SELECT count(*) FROM sqlite_schema WHERE name = 'project_history'";
        let tables: u32 = store.conn().query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(tables, 0);
    }
}

#[test]
fn every_stop_is_there_once_while_it_lasts_and_after_it() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    stop(&mut store, User, "first");
    let one = "‖ stopped: by you: first";
    assert_eq!(shown(&fixture), [one]);
    let at = store.stop().unwrap().unwrap().at;

    store.start_project().unwrap();
    let start = "↻ started: by you";
    assert_eq!(shown(&fixture), [one, start]);
    // It is still when it was stopped, and not when that was over.
    let kept = store.project_history().unwrap();
    assert_eq!(kept.entries[0].at, at);

    stop(&mut store, Nook, "a hook");
    let nook = "✗ stopped: by Nook: a hook";
    assert_eq!(shown(&fixture), [one, start, nook]);
    // A person cannot replace that one, so there was no other.
    stop(&mut store, User, "third");
    assert_eq!(shown(&fixture), [one, start, nook]);
}

#[test]
fn a_stop_that_says_the_same_again_is_the_same_and_another_one_follows_it() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    stop(&mut store, User, "first");
    let before = store.stop().unwrap();
    let mut recorded = store.subscribe();
    recorded.borrow_and_update();
    stop(&mut store, User, "first");
    assert_eq!(store.stop().unwrap(), before);
    assert!(!recorded.has_changed().unwrap());

    stop(&mut store, User, "second");
    store.stop_project(User, None).unwrap();
    stop(&mut store, Nook, "second");
    let expected = [
        "‖ stopped: by you: first",
        "‖ stopped: by you: second",
        "‖ stopped: by you",
        "✗ stopped: by Nook: second",
    ];
    assert_eq!(shown(&fixture), expected);
}

#[test]
fn two_clients_that_start_a_project_start_it_once() {
    let fixture = Fixture::new();
    let [mut first, mut second] = [fixture.open(), fixture.open()];
    stop(&mut first, User, "first");
    assert!(second.stop().unwrap().is_some());
    first.start_project().unwrap();
    second.start_project().unwrap();
    assert_eq!(shown(&fixture).len(), 2);
}

/// A daemon that is killed in between leaves what was committed, as a write that fails does.
#[test]
fn a_start_or_a_stop_that_fails_half_way_changes_nothing() {
    for refused in ["INSERT ON project_history", "DELETE ON project_stop"] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        stop(&mut store, User, "first");
        store.start_project().unwrap();
        stop(&mut store, User, "second");
        let before = shown(&fixture);
        assert_eq!(before.len(), 3);
        refuse(&store, "refusal", refused);

        store.start_project().unwrap_err();
        assert_eq!(shown(&fixture), before, "{refused}");
        assert!(store.stop().unwrap().is_some());

        store.conn().execute_batch("DROP TRIGGER refusal").unwrap();
        refuse(&store, "refusal", "INSERT ON project_stop");
        let failed = store.stop_project(User, Some("third".to_owned()));
        failed.unwrap_err();
        assert_eq!(shown(&fixture), before);
    }
}

#[test]
fn a_stop_that_cannot_be_read_spoils_no_other_and_can_be_started() {
    // No JSON, and no UTF-8 either.
    for (broken, why) in [("'{'", "EOF"), ("CAST(x'ff' AS TEXT)", "expected value")] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        stop(&mut store, User, "first");
        store.start_project().unwrap();
        stop(&mut store, User, "second");
        let broken = format!("UPDATE project_stop SET data = {broken}");
        store.conn().execute_batch(&broken).unwrap();
        // As everything about the project, until it is started.
        store.project_history().unwrap_err();
        store.snapshot().unwrap_err();

        store.start_project().unwrap();
        stop(&mut store, User, "third");

        let shown = shown(&fixture);
        let unreadable = format!("? unreadable: a stop of the project: {why}");
        assert!(shown[2].starts_with(&unreadable), "{shown:?}");
        let others = [&shown[0], &shown[1], &shown[3], &shown[4]];
        let expected = [
            "‖ stopped: by you: first",
            "↻ started: by you",
            "↻ started: by you",
            "‖ stopped: by you: third",
        ];
        assert_eq!(others, expected);
    }
}

#[test]
fn only_the_last_stops_and_starts_are_kept() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let times = MOST / 2 + 1;
    for number in 1..=times {
        stop(&mut store, User, &number.to_string());
        store.start_project().unwrap();
    }
    let history = store.project_history().unwrap();
    assert_eq!((history.left_out, history.entries.len()), (2, MOST));
    let first = history.entries[0].reason.as_deref();
    assert_eq!(first, Some("by you: 2"));
    let sql = "SELECT count(*) FROM project_history";
    let kept: usize = store.conn().query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(kept, MOST);

    // The one that lasts counts too.
    stop(&mut store, User, "now");
    let history = store.project_history().unwrap();
    assert_eq!((history.left_out, history.entries.len()), (3, MOST));
}

/// Each one ends the one before, and nobody starts the project.
#[test]
fn a_project_that_is_stopped_again_and_again_keeps_only_the_last_stops() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    for number in 1..=MOST + 3 {
        stop(&mut store, User, &number.to_string());
    }
    let sql = "SELECT count(*) FROM project_history";
    let kept: usize = store.conn().query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(kept, MOST);
    // Two are not kept, and with the one that lasts there is one more than are shown.
    let history = store.project_history().unwrap();
    assert_eq!((history.left_out, history.entries.len()), (3, MOST));
    let first = history.entries[0].reason.as_deref();
    assert_eq!(first, Some("by you: 4"));
}

/// Only events say it, so it is there for the time before there was a history, too.
#[test]
fn the_stops_of_the_automatic_retries_come_from_the_events() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    { store.change_state(id, change(Preparing, Failed, "test")) }.unwrap();
    for _ in 0..FAILURES_IN_A_ROW {
        let mut again = change(Failed, Preparing, "test");
        again.auto_retry = true;
        store.change_state(id, again).unwrap();
        let mut failed = change(Preparing, Failed, "test");
        failed.run_end = Some(crate::retry_stop::RunEnd::Failed);
        store.change_state(id, failed).unwrap();
    }
    let at = store.retry_stop().unwrap().unwrap().at;
    store.allow_retries().unwrap();

    let retries = [
        "✗ retries: stopped by Nook: 5 failed in a row, the last one in task 1",
        "↻ retries: allowed again by you",
    ];
    assert_eq!(shown(&fixture), retries);
    // Reading twice from one store does not count twice.
    let history = store.project_history().unwrap();
    assert_eq!(history, store.project_history().unwrap());
    assert_eq!(history.entries[0].at, at);

    // It can be in the same millisecond, so its place among them is not known here.
    let project = "‖ stopped: by you: later";
    stop(&mut store, User, "later");
    let mut both = shown(&fixture);
    both.sort_by_key(|entry| entry == project);
    assert_eq!(both, [retries[0], retries[1], project]);
}
