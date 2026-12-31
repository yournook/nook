use nook_protocol::event::CheckStarted;

use crate::records::queue::Reschedule;
use crate::records::stop::StoppedBy::{Nook, User};
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, change, created};
use crate::records::task::TaskId;
use crate::records::task::TaskState::{
    self, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying, Waiting,
};

fn in_state(state: TaskState, branch: &str) -> nook_protocol::event::TaskCreated {
    nook_protocol::event::TaskCreated {
        state,
        ..created(branch)
    }
}

#[test]
fn the_last_stop_counts_but_one_by_nook_stays_until_a_person_starts_the_project() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    assert_eq!(store.stop().unwrap(), None);
    let mut stop = |by, reason: &str| {
        let stop = store.stop_project(by, Some(reason.to_owned())).unwrap();
        // Another daemon reads the same.
        assert_eq!(fixture.open().stop().unwrap().as_ref(), Some(&stop));
        (stop.by, stop.reason.unwrap())
    };
    assert_eq!(stop(User, "first"), (User, "first".to_owned()));
    assert_eq!(stop(User, "second"), (User, "second".to_owned()));
    assert_eq!(stop(Nook, "a hook"), (Nook, "a hook".to_owned()));
    assert_eq!(stop(User, "third"), (Nook, "a hook".to_owned()));
    assert_eq!(stop(Nook, "another"), (Nook, "a hook".to_owned()));

    store.start_project().unwrap();
    assert_eq!(fixture.open().stop().unwrap(), None);
}

#[test]
fn a_stop_that_says_the_same_again_is_the_same() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let first = store.stop_project(User, Some("first".to_owned())).unwrap();
    let mut recorded = store.subscribe();
    recorded.borrow_and_update();
    let again = store.stop_project(User, Some("first".to_owned())).unwrap();
    assert_eq!(again, first);
    assert_eq!(store.stop().unwrap(), Some(first));
    assert!(!recorded.has_changed().unwrap());
}

#[test]
fn a_project_that_is_not_stopped_can_be_started() {
    let fixture = Fixture::new();
    // The first one refuses each write, because the project has no database yet.
    let without = EventStore::open(&fixture.nook, &fixture.project).unwrap();
    for mut store in [without, fixture.open()] {
        store.start_project().unwrap();
        assert_eq!(store.stop().unwrap(), None);
    }
}

#[test]
fn a_stop_that_cannot_be_read_ends_with_the_start() {
    // No JSON, and no UTF-8 either.
    for broken in ["'{'", "CAST(x'ff' AS TEXT)"] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        store.stop_project(User, None).unwrap();
        let broken = format!("UPDATE project_stop SET data = {broken}");
        store.conn().execute_batch(&broken).unwrap();
        // As everything about the project, until it is started.
        store.stop().unwrap_err();
        store.snapshot().unwrap_err();

        store.start_project().unwrap();
        assert_eq!(store.stop().unwrap(), None);
        store.snapshot().unwrap();
    }
}

#[test]
fn a_stop_and_a_start_wake_who_follows_the_store() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut recorded = store.subscribe();
    store.stop_project(User, None).unwrap();
    assert!(recorded.has_changed().unwrap());
    recorded.borrow_and_update();
    store.start_project().unwrap();
    assert!(recorded.has_changed().unwrap());
}

#[test]
fn a_stopped_project_refuses_what_starts_something_and_nothing_else() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    for (branch, state) in [
        ("1", Preparing),
        ("2", Running),
        ("3", Verifying),
        ("4", NeedsReview),
        ("5", Queued),
        ("6", Failed),
    ] {
        store.create_task(|_| in_state(state, branch)).unwrap();
    }
    store.stop_project(User, Some("a test".to_owned())).unwrap();
    // Another store of the project knows it too.
    let mut store = fixture.open();
    let id = |id| TaskId::new(id).unwrap();
    let refusal = "the project is stopped: a test; `nook project start` starts it again";

    let new = store.create_task(|_| created("7")).unwrap_err();
    assert_eq!(new.to_string(), refusal);
    for (task, from, to) in [
        (1, Preparing, Running),
        (4, NeedsReview, Verifying),
        (4, NeedsReview, Running),
        (5, Queued, Preparing),
        (6, Failed, Preparing),
    ] {
        let refused = store.change_state(id(task), change(from, to, "test"));
        assert_eq!(refused.unwrap_err().to_string(), refusal, "{from} to {to}");
        assert_eq!(store.task(id(task)).unwrap().state, from);
    }
    let gate = CheckStarted {
        name: "test".to_owned(),
        number: 1,
        total: 1,
    };
    let refused = store.record_check_started(id(3), gate.clone());
    assert_eq!(refused.unwrap_err().to_string(), refusal);

    // What ran ends, gates that are to run again wait, a person decides, and tasks are asked
    // for and wait.
    for (task, from, to) in [
        (1, Preparing, TaskState::Error),
        (2, Running, Verifying),
        (3, Verifying, Verifying),
        (5, Queued, Queued),
        (3, Verifying, Passed),
        (4, NeedsReview, Passed),
        (6, Failed, Queued),
    ] {
        let moved = store.change_state(id(task), change(from, to, "test"));
        assert_eq!(moved.unwrap().state, to);
    }
    for (branch, state) in [("7", Queued), ("8", Waiting)] {
        store.create_task(|_| in_state(state, branch)).unwrap();
    }
    let after = Reschedule {
        after: vec![id(2)],
        ..Reschedule::default()
    };
    assert_eq!(store.reschedule(id(5), &after).unwrap().state, Waiting);

    store.start_project().unwrap();
    store.record_check_started(id(2), gate).unwrap();
}
