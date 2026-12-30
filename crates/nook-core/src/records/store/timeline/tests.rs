//! The history of a task from the database. They protect
//! `docs/task-history.md#what-the-entries-say`.

use nook_protocol::event::StateChanged;

use crate::records::store::fixture::{Fixture, change, created, update_events};
use crate::records::task::{TaskId, TaskState};
use crate::records::timeline::What;

fn stop(reason: &str) -> StateChanged {
    change(TaskState::Preparing, TaskState::Error, reason)
}

fn retry() -> StateChanged {
    change(TaskState::Error, TaskState::Preparing, "again")
}

#[test]
fn it_has_only_what_happened_to_the_task_also_around_an_event_that_cannot_be_read() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let mut create = |branch| store.create_task(|_| created(branch)).unwrap().id;
    let (one, other) = (create("nook/1"), create("nook/2"));
    store.change_state(one, stop("the setup failed")).unwrap();
    store.change_state(other, stop("not of this task")).unwrap();
    store.change_state(one, retry()).unwrap();
    store.change_state(one, stop("the disk is full")).unwrap();
    drop(store);
    let database = fixture.nook.database(&fixture.project);
    update_events(
        &database,
        "data = '{}' WHERE task_id = 1 AND data LIKE '%the setup failed%'",
    );

    let store = fixture.open();
    let history = store.timeline(one).unwrap();
    let shown: Vec<_> = { history.entries.iter() }
        .map(|entry| (entry.what, entry.reason.as_deref().unwrap()))
        .collect();
    assert_eq!(
        shown[1..],
        [
            (What::Retried, "by you"),
            (What::Stopped, "the disk is full")
        ]
    );
    assert_eq!(shown[0].0, What::Unreadable);
    assert!(
        shown[0]
            .1
            .starts_with("the reason is not known: event 3 in "),
        "{shown:?}"
    );
    assert_eq!(history.stops, 1);

    let missing = store.timeline(TaskId::new(9).unwrap()).unwrap_err();
    assert!(
        matches!(missing, crate::Error::TaskNotFound { .. }),
        "{missing}"
    );
}
