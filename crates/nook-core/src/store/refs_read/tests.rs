use std::time::Duration;

use crate::check::event::samples::sample_result;
use crate::config::{Failure, OnFail};
use crate::event::{CheckOutcome, CheckResult, Event, RefsRead, StateChanged};
use crate::limit_wait::LimitStep;
use crate::paths::NookDir;
use crate::reach::compare;
use crate::reach::event::samples::sample_repos;
use crate::recovery::kept::{Kept, StopOf};
use crate::store::fixture::{Fixture, change, created, note};
use crate::store::{EventStore, Stores};
use crate::task::TaskState::{self, Error, Failed, Passed, Preparing, Running, Verifying};
use crate::task::event::samples::sample_limit;
use crate::task::{StoppedBy, TaskId};
use crate::transition::Trigger;

/// Refuses all that is kept.
const REFUSES: &str = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                           BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";

fn read(commit: &str) -> RefsRead {
    RefsRead {
        as_of: 1,
        refs: [("refs/heads/main".to_owned(), commit.to_owned())].into(),
        settings: [("config core.bare".to_owned(), "sha256:0ff".to_owned())].into(),
    }
}

fn two_tasks(store: &mut EventStore) -> [TaskId; 2] {
    ["nook/1", "nook/2"].map(|branch| store.create_task(|_| created(branch)).unwrap().id)
}

#[test]
fn the_last_refs_that_a_run_read_are_kept_until_it_ends_and_are_no_event() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let [one, other] = two_tasks(&mut store);
    assert_eq!(store.kept(one).unwrap(), Kept::default());
    let last = store.last_seq().unwrap();

    store.keep_refs_read(one, &read("a")).unwrap();
    store.keep_refs_read(one, &read("b")).unwrap();
    store.keep_refs_read(other, &read("c")).unwrap();

    assert_eq!(store.last_seq().unwrap(), last);
    for (from, to) in [(Preparing, Running), (Running, Verifying)] {
        store.change_state(one, change(from, to, "moved")).unwrap();
        store.record_note(one, note("it goes on")).unwrap();
        // The daemon that starts after a crash opens the database again.
        assert_eq!(fixture.open().kept(one).unwrap().read, Some(read("b")));
    }

    let ends = change(Verifying, Error, "it crashed");
    store.change_state(one, ends).unwrap();

    assert_eq!(store.kept(one).unwrap(), Kept::default());
    assert_eq!(store.kept(other).unwrap().read, Some(read("c")));
}

#[test]
fn who_stopped_a_run_first_is_kept_whatever_else_becomes_known() {
    let mut store = Fixture::new().open();
    let [one, other] = two_tasks(&mut store);

    store.keep_stop(StopOf::User, |id| id == one);
    assert_eq!(store.kept(other).unwrap(), Kept::default());
    store.keep_stop(StopOf::Daemon, |_| true);
    // The project is not there, so this cannot be read, which is as good.
    let given = sample_repos().given;
    let others = compare::read(&NookDir::new("/nowhere"), given, Duration::from_secs(60));
    store.keep_others(one, &others).unwrap();
    store.keep_refs_read(one, &read("a")).unwrap();
    let end = change(Preparing, Error, "the end");
    store.keep_end(one, &end);

    let expected = Kept {
        read: Some(read("a")),
        ended: Some(end),
        stopped: Some(StopOf::User),
        stopped_too: Some(StopOf::Daemon),
        others,
    };
    assert_eq!(expected.others.len(), 1);
    assert_eq!(store.kept(one).unwrap(), expected);
    let of_other = store.kept(other).unwrap();
    assert_eq!(of_other.stopped, Some(StopOf::Daemon));
    assert_eq!(of_other.others, []);

    store.forget_refs_read(one).unwrap();
    let expected = Kept {
        read: None,
        others: Vec::new(),
        // That of an earlier step says nothing about what starts now.
        ended: None,
        ..expected
    };
    assert_eq!(store.kept(one).unwrap(), expected);
    store.keep_end(one, &change(Preparing, Error, "the end"));
    store.keep_refs_read(one, &read("b")).unwrap();
    assert_eq!(store.kept(one).unwrap().ended, None);
}

/// As on a full disk. The daemon still has to record it once there is room.
#[test]
fn how_a_step_ended_is_known_to_the_same_daemon_also_if_it_cannot_be_kept() {
    let fixture = Fixture::new();
    let stores = Stores::new(fixture.nook.clone());
    let mut store = stores.create(&fixture.project).unwrap();
    let [one, other] = two_tasks(&mut store);
    let end = change(Preparing, Error, "the end");
    let refuse = |store: &EventStore| store.conn().execute_batch(REFUSES).unwrap();
    let allow = |store: &EventStore| {
        let drops = "DROP TRIGGER refusal";
        store.conn().execute_batch(drops).unwrap();
    };
    refuse(&store);

    store.keep_end(one, &end);

    let of_this_daemon = stores.create(&fixture.project).unwrap();
    let kept = of_this_daemon.kept(one).unwrap();
    assert_eq!(kept.ended, Some(end.clone()));
    assert_eq!(store.kept(other).unwrap(), Kept::default());
    assert_eq!(fixture.open().kept(one).unwrap(), Kept::default());

    // The next step of the run has another end.
    allow(&store);
    store.keep_refs_read(one, &read("a")).unwrap();
    assert_eq!(store.kept(one).unwrap().ended, None);

    refuse(&store);
    store.keep_end(one, &end);
    allow(&store);
    store.forget_refs_read(one).unwrap();
    assert_eq!(store.kept(one).unwrap().ended, None);

    refuse(&store);
    store.keep_end(one, &end);
    allow(&store);
    store.change_state(one, end).unwrap();
    assert_eq!(store.kept(one).unwrap(), Kept::default());
}

#[test]
fn nothing_is_kept_about_a_task_that_has_ended() {
    let mut store = Fixture::new().open();
    let [one, _] = two_tasks(&mut store);
    let end = change(Preparing, Error, "it failed");
    store.change_state(one, end.clone()).unwrap();

    store.keep_stop(StopOf::Daemon, |_| true);
    store.keep_end(one, &end);

    assert_eq!(store.kept(one).unwrap(), Kept::default());
    // Whoever stops it is told that it had ended before.
    assert!(!store.keep_stop(StopOf::User, |id| id == one));
    assert!(store.keep_stop(StopOf::User, |id| id != one));
}

/// The end of a run that failed in the state `from`, whose agent had reached a limit.
fn fails(from: TaskState) -> StateChanged {
    let end = change(from, Error, "it failed").with_usage_limit(Some(sample_limit()));
    end.with_failure(Some(Failure::Agent))
}

/// The last change of the state of the task `id`, as it was recorded.
fn last(store: &EventStore, id: TaskId) -> StateChanged {
    let events = store.events(id).unwrap().into_iter().rev();
    let mut changes = events.filter_map(|recorded| match recorded.event {
        Event::StateChanged(change) => Some(change),
        _ => None,
    });
    changes.next().unwrap()
}

/// What is recorded as the `end` of a task that `by` stopped before.
fn ends_after_stop(by: StopOf, end: &StateChanged) -> StateChanged {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let [one, _] = two_tasks(&mut store);
    let begins = change(Preparing, end.from, "moved");
    store.change_state(one, begins).unwrap();
    assert!(store.keep_stop(by, |id| id == one));
    store.change_state(one, end.clone()).unwrap();
    last(&store, one)
}

#[test]
fn nothing_follows_by_itself_after_an_end_that_is_recorded_after_a_stop_by_the_user() {
    let retried = fails(Running);
    let resumed = fails(Running).with_failure(None).waiting_for_limit(true);
    let resumed_again = StateChanged {
        limit_step: Some(LimitStep::StillWaits),
        ..resumed.clone()
    };
    let checks = StateChanged {
        to: Failed,
        ..fails(Verifying)
    };
    for end in [retried, resumed, resumed_again, checks] {
        assert_eq!(ends_after_stop(StopOf::Daemon, &end), end);
        // What came of the run is still there.
        let expected = StateChanged {
            reason: "it failed; the user stopped the task".to_owned(),
            interrupted: true,
            failure: None,
            limit_step: None,
            ..end.clone()
        };
        assert_eq!(ends_after_stop(StopOf::User, &end), expected);
    }

    // What a person had pushed during the gates would start them again.
    for trigger in [Trigger::CheckNotStarted, Trigger::CommitFailed] {
        let no_verdict = StateChanged {
            ..StateChanged::new(Verifying, trigger, "no verdict".to_owned()).unwrap()
        };
        let by_the_daemon = StateChanged {
            stopped_by: Some(StoppedBy::Daemon),
            ..no_verdict.clone()
        };
        assert_eq!(ends_after_stop(StopOf::Daemon, &no_verdict), by_the_daemon);
        // It says still why there is no verdict.
        let by_a_person = StateChanged {
            stopped_by: Some(StoppedBy::Person),
            ..no_verdict.clone()
        };
        assert_eq!(ends_after_stop(StopOf::User, &no_verdict), by_a_person);
    }

    // Nothing would follow these, so the stop changes nothing about them.
    let passed = change(Verifying, Passed, "all is well");
    assert_eq!(ends_after_stop(StopOf::User, &passed), passed);
    let failed = fails(Running).with_failure(None);
    assert_eq!(ends_after_stop(StopOf::User, &failed), failed);
    // The task is where it was before the conversation that the user stopped.
    let back = StateChanged::back_to(fails(Running));
    assert!(back.failure.is_some());
    assert_eq!(ends_after_stop(StopOf::User, &back), back);
}

#[test]
fn a_stop_counts_only_for_its_task_and_only_until_the_run_has_ended() {
    for is_refused in [false, true] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [one, other] = two_tasks(&mut store);
        if is_refused {
            store.conn().execute_batch(REFUSES).unwrap();
        }
        assert!(store.keep_stop(StopOf::User, |id| id == one));

        store.change_state(other, fails(Preparing)).unwrap();
        assert_eq!(last(&store, other), fails(Preparing), "{is_refused}");
        // Another state is not the end.
        let runs = change(Preparing, Running, "moved");
        store.change_state(one, runs).unwrap();
        store.change_state(one, fails(Running)).unwrap();
        assert_eq!(last(&store, one).failure, None, "{is_refused}");

        let again = StateChanged::new(Error, Trigger::Resume, "again".to_owned());
        store.change_state(one, again.unwrap()).unwrap();
        assert_eq!(store.task(one).unwrap().state, Preparing);
        store.change_state(one, fails(Preparing)).unwrap();
        assert_eq!(last(&store, one), fails(Preparing), "{is_refused}");
    }
}

/// The stop was only for the conversation of the run, whose checks go on.
#[test]
fn a_stop_that_is_forgotten_changes_nothing_about_the_end_of_its_run() {
    for is_refused in [false, true] {
        let mut store = Fixture::new().open();
        let [one, other] = two_tasks(&mut store);
        if is_refused {
            store.conn().execute_batch(REFUSES).unwrap();
        }
        assert!(store.keep_stop(StopOf::User, |_| true));

        store.forget_stop_of_user(one);

        assert_eq!(store.kept(one).unwrap().stopped, None);
        for (id, is_stopped) in [(one, false), (other, true)] {
            store.change_state(id, fails(Preparing)).unwrap();
            let end = last(&store, id);
            assert_eq!(end.interrupted, is_stopped, "{is_refused}: {end:?}");
        }
    }
}

/// The user can stop a conversation again and again, and the daemon at any time between.
#[test]
fn that_the_daemon_stops_a_run_is_there_once_the_stop_of_the_user_is_forgotten() {
    use StopOf::{Daemon, User};
    for (stops, first, is_left) in [
        (&[User][..], User, None),
        (&[User, User], User, None),
        (&[Daemon], Daemon, Some(Daemon)),
        (&[User, Daemon], User, Some(Daemon)),
        (&[Daemon, User], Daemon, Some(Daemon)),
        (&[User, Daemon, User], User, Some(Daemon)),
        (&[Daemon, User, Daemon], Daemon, Some(Daemon)),
    ] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [one, other] = two_tasks(&mut store);
        for &by in stops {
            assert!(store.keep_stop(by, |_| true));
        }
        assert_eq!(store.kept(one).unwrap().stopped, Some(first), "{stops:?}");

        // Another time changes nothing.
        for _ in 0..2 {
            store.forget_stop_of_user(one);
            // The daemon that starts next opens the database again.
            let kept = fixture.open().kept(one).unwrap();
            assert_eq!(kept.stopped, is_left, "{stops:?}");
            assert_eq!(kept.stopped_too, None, "{stops:?}");
        }
        let of_other = store.kept(other).unwrap().stopped;
        assert_eq!(of_other, Some(first), "{stops:?}");

        // Nor does the user stop what goes on by itself.
        store.change_state(one, fails(Preparing)).unwrap();
        assert_eq!(last(&store, one), fails(Preparing), "{stops:?}");
    }
}

/// A daemon of an earlier version can have kept it, and Nook was updated since.
#[test]
fn who_stopped_a_run_is_read_also_if_only_one_could_be_kept() {
    let mut store = Fixture::new().open();
    let [one, _] = two_tasks(&mut store);
    let kept = r#"{"read":null,"ended":null,"stopped":"user","others":[]}"#;
    let insert = "INSERT INTO refs_read (task_id, data) VALUES (?1, ?2)";
    let params = rusqlite::params![one, kept];
    store.conn().execute(insert, params).unwrap();

    assert_eq!(store.kept(one).unwrap().stopped, Some(StopOf::User));
    assert!(store.keep_stop(StopOf::Daemon, |id| id == one));
    store.forget_stop_of_user(one);
    assert_eq!(store.kept(one).unwrap().stopped, Some(StopOf::Daemon));
}

#[test]
fn a_stop_that_cannot_be_kept_is_known_to_each_store_of_the_daemon() {
    for by in [StopOf::User, StopOf::Daemon] {
        let fixture = Fixture::new();
        let stores = Stores::new(fixture.nook.clone());
        let [mut stops, mut runs] = [(); 2].map(|()| stores.create(&fixture.project).unwrap());
        let [one, _] = two_tasks(&mut runs);
        runs.conn().execute_batch(REFUSES).unwrap();

        assert!(stops.keep_stop(by, |id| id == one));
        assert_eq!(runs.kept(one).unwrap(), Kept::default());
        runs.change_state(one, fails(Preparing)).unwrap();

        let is_retried = last(&runs, one).failure.is_some();
        assert_eq!(is_retried, by == StopOf::Daemon, "{by:?}");
        assert!(!stops.keep_stop(by, |id| id == one), "{by:?}");
    }
}

#[test]
fn a_stop_of_the_daemon_that_cannot_be_kept_stays_once_that_of_the_user_is_forgotten() {
    use StopOf::{Daemon, User};
    for (stops, is_left) in [
        (&[User][..], None),
        (&[Daemon], Some(Daemon)),
        (&[User, Daemon], Some(Daemon)),
        (&[Daemon, User], Some(Daemon)),
    ] {
        let mut store = Fixture::new().open();
        let [one, _] = two_tasks(&mut store);
        store.conn().execute_batch(REFUSES).unwrap();
        for &by in stops {
            assert!(store.keep_stop(by, |id| id == one));
        }
        let known =
            |store: &EventStore| crate::store::lock(&store.folded).stopped.get(&one).cloned();
        assert_eq!(known(&store).unwrap().stopped, Some(stops[0]), "{stops:?}");

        store.forget_stop_of_user(one);

        let is_known = known(&store).map(|stops| stops.stopped);
        assert_eq!(is_known, is_left.map(Some), "{stops:?}");
    }
}

/// As while another program makes a backup of it.
#[test]
fn a_stop_while_the_database_is_locked_says_whether_the_task_had_ended() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let [ended, runs] = two_tasks(&mut store);
    store.change_state(ended, fails(Preparing)).unwrap();
    let other = fixture.open();
    other.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    // The lock stays, so there is nothing to wait for.
    store.conn().busy_timeout(Duration::ZERO).unwrap();

    assert!(!store.keep_stop(StopOf::User, |id| id == ended));
    assert!(store.keep_stop(StopOf::User, |id| id == runs));

    other.conn().execute_batch("ROLLBACK").unwrap();
    store.change_state(runs, fails(Preparing)).unwrap();
    assert_eq!(last(&store, runs).failure, None);
}

/// What a run stopped that ends with `trigger` after `before`. What is kept is all that another
/// daemon knows of it.
fn stopped_by(trigger: Trigger, before: impl Fn(&mut EventStore, TaskId)) -> Option<StoppedBy> {
    let mut store = Fixture::new().open();
    let [one, _] = two_tasks(&mut store);
    before(&mut store, one);
    store
        .change_state(one, ends_with(trigger))
        .unwrap()
        .stopped_by
}

fn ends_with(trigger: Trigger) -> StateChanged {
    StateChanged::new(Preparing, trigger, "end".to_owned()).unwrap()
}

#[test]
fn a_run_that_fails_because_the_daemon_stops_was_stopped_by_that() {
    use StoppedBy::{Daemon, Person, Preparation};
    use Trigger::{Interrupted, PreparationFailed};

    let stops = |store: &mut EventStore, by| assert!(store.keep_stop(by, |_| true));
    let nothing = |_: &mut EventStore, _| {};
    assert_eq!(stopped_by(PreparationFailed, nothing), Some(Preparation));
    let with_daemon = |store: &mut EventStore, _| stops(store, StopOf::Daemon);
    assert_eq!(stopped_by(PreparationFailed, with_daemon), Some(Daemon));
    // The database cannot keep it, and this daemon knows it all the same.
    let not_kept = |store: &mut EventStore, _| {
        store.conn().execute_batch(REFUSES).unwrap();
        store.keep_stop(StopOf::Daemon, |_| true);
    };
    assert_eq!(stopped_by(PreparationFailed, not_kept), Some(Daemon));
    let failed_before = |store: &mut EventStore, id| {
        store.keep_end(id, &ends_with(PreparationFailed));
        stops(store, StopOf::Daemon);
    };
    let found = stopped_by(PreparationFailed, failed_before);
    assert_eq!(found, Some(Preparation));
    let by_user = |store: &mut EventStore, _| stops(store, StopOf::User);
    assert_eq!(stopped_by(PreparationFailed, by_user), Some(Preparation));
    // A person stopped it before the daemon did.
    let by_both = |store: &mut EventStore, _| {
        stops(store, StopOf::User);
        stops(store, StopOf::Daemon);
    };
    assert_eq!(stopped_by(Interrupted, by_both), Some(Person));
    assert_eq!(stopped_by(Interrupted, with_daemon), Some(Person));

    // The daemon is killed after it kept how the step ended, and the next one records that.
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let [one, other] = two_tasks(&mut store);
    stops(&mut store, StopOf::Daemon);
    store.keep_end(one, &ends_with(PreparationFailed));
    drop(store);
    let mut next = fixture.open();
    let kept = next.kept(one).unwrap().ended.unwrap();
    assert_eq!(kept.stopped_by, Some(Daemon));
    let recorded = next.change_state(one, kept).unwrap();
    assert_eq!(recorded.stopped_by, Some(Daemon));
    // Only the database is left of the daemon that stopped it.
    let recorded = next.change_state(other, ends_with(PreparationFailed));
    assert_eq!(recorded.unwrap().stopped_by, Some(Daemon));
}

/// The other gates could not end after the stop, and what failed the run is that gate.
#[test]
fn a_gate_that_failed_before_the_daemon_stopped_stays_what_stopped_the_run() {
    for (outcome, on_fail, by) in [
        (CheckOutcome::Failed, OnFail::Fail, StoppedBy::Gate),
        // Nobody knows what the others would have said.
        (CheckOutcome::Passed, OnFail::Fail, StoppedBy::Daemon),
        (CheckOutcome::Failed, OnFail::Review, StoppedBy::Daemon),
    ] {
        let mut store = Fixture::new().open();
        let [one, _] = two_tasks(&mut store);
        for (from, to) in [(Preparing, Running), (Running, Verifying)] {
            store.change_state(one, change(from, to, "moved")).unwrap();
        }
        let result = CheckResult {
            on_fail,
            outcome,
            ..sample_result()
        };
        store.record(one, Event::CheckResult(result)).unwrap();
        assert!(store.keep_stop(StopOf::Daemon, |_| true));
        let end = StateChanged::new(Verifying, Trigger::CheckNotStarted, "end".to_owned());
        let ended = store.change_state(one, end.unwrap()).unwrap();
        assert_eq!(ended.stopped_by, Some(by), "{outcome:?} {on_fail:?}");
    }
}
