use nook_protocol::earlier::event::samples::sample_built_on;
use nook_protocol::event::{CommitRecorded, Event};

use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, change, created, update_events};
use crate::records::task::TaskId;
use crate::records::task::TaskState::{Error, Failed, Passed, Preparing, Queued, Running};

#[test]
fn it_is_the_first_end_after_the_event_and_not_what_came_later() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let other = store.create_task(|_| created("nook/2")).unwrap().id;
    let start = store.last_seq().unwrap();
    let failed = |reason| change(Preparing, Failed, reason);
    store.change_state(other, failed("the other")).unwrap();
    let runs = change(Preparing, Running, "it runs");
    store.change_state(id, runs).unwrap();
    assert_eq!(store.first_end(id, start).unwrap(), None);

    let first = change(Running, Failed, "the first");
    let first = store.change_state(id, first).unwrap();
    assert_eq!(store.first_end(id, start).unwrap().as_ref(), Some(&first));
    for next in [
        change(Failed, Queued, "again"),
        change(Queued, Preparing, "starts"),
        change(Preparing, Passed, "the second"),
    ] {
        store.change_state(id, next).unwrap();
        assert_eq!(store.first_end(id, start).unwrap().as_ref(), Some(&first));
    }
    let later = store.first_end(id, first.state_event).unwrap().unwrap();
    assert_eq!((later.state, later.reason.as_str()), (Passed, "the second"));

    let unknown = TaskId::new(9).unwrap();
    let error = store.first_end(unknown, 0).unwrap_err();
    assert!(
        matches!(error, crate::Error::TaskNotFound { .. }),
        "{error:?}"
    );
}

/// Who waits for the end must not wait for ever.
#[test]
fn an_end_that_cannot_be_read_is_one_too() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let start = store.last_seq().unwrap();
    let failed = change(Preparing, Failed, "the end");
    store.change_state(id, failed).unwrap();
    drop(store);
    let database = fixture.nook.database(&fixture.project);
    update_events(&database, "data = '{}' WHERE data LIKE '%the end%'");

    let end = fixture.open().first_end(id, start).unwrap();

    assert_eq!(end.map(|task| task.state), Some(Error));
}

#[test]
fn it_says_what_the_earlier_task_was_at_that_end() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let earlier = store.create_task(|_| created("nook/1")).unwrap().id;
    let id = store.create_task(|_| created("nook/2")).unwrap().id;
    let start = store.last_seq().unwrap();
    let commit = |store: &mut EventStore, commit: &str| {
        let commit = CommitRecorded {
            commit: commit.to_owned(),
            created: true,
        };
        store
            .record(earlier, Event::CommitRecorded(commit))
            .unwrap();
    };
    commit(&mut store, "c1");
    // It has c2 of task 1.
    store
        .record(id, Event::ChangesTaken(sample_built_on()))
        .unwrap();
    commit(&mut store, "c3");
    store
        .change_state(id, change(Preparing, Passed, "the end"))
        .unwrap();
    commit(&mut store, "c4");

    let end = store.first_end(id, start).unwrap().unwrap();

    let [found] = end.earlier.as_slice() else {
        panic!("{:?}", end.earlier);
    };
    assert_eq!(
        (found.had.as_deref(), found.now.as_deref()),
        (Some("c2"), Some("c3"))
    );
}
