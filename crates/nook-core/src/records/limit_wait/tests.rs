use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_agent::ReachedLimit;
use nook_protocol::event::StateChanged;

use super::NoResume;
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskState;
use crate::records::task::event::samples::sample_limit;
use crate::records::transition::Trigger;

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// The end of an agent that stopped at a limit which is over at `end`.
fn limited(end: Option<u64>) -> StateChanged {
    let stop = StateChanged::new(
        TaskState::Running,
        Trigger::AgentFailed,
        "usage limit".into(),
    );
    let limit = ReachedLimit {
        ends_at: end.map(at),
        ..sample_limit()
    };
    let stop = stop.unwrap().with_usage_limit(Some(limit));
    stop.waiting_for_limit(true)
}

#[test]
fn a_person_can_keep_nook_from_resuming_a_task_that_waits_for_a_limit() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let fire = |store: &mut EventStore, trigger| {
        let state = store.task(id).unwrap().state;
        let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        store.change_state(id, change).unwrap();
    };
    fire(&mut store, Trigger::PreparationSucceeded);
    let refused = store.decline_resume(id).unwrap_err().to_string();
    let says = "task 1 has started already and is running; `nook task stop 1` stops it";
    assert_eq!(refused, says);
    store.change_state(id, limited(Some(5_000))).unwrap();

    // Also if Nook could not start it when that was due.
    let planned = store.task(id).unwrap().next_start().unwrap();
    store
        .record_start_failed(id, planned, "no settings".to_owned())
        .unwrap();
    assert_eq!(store.task(id).unwrap().next_start(), None);
    let declined = store.decline_resume(id).unwrap();

    assert_eq!(declined, store.task(id).unwrap());
    assert_eq!(declined.state, TaskState::Error);
    assert_eq!(declined.no_resume(), Some(NoResume::Declined));
    assert_eq!(declined.planned_start(), None);
    assert_eq!(declined.start_failed, None);
    let events = store.events(id).unwrap().len();
    let refused = store.decline_resume(id).unwrap_err().to_string();
    let says = "task 1 is error and does not wait for the end of a usage limit, so nothing was \
                changed";
    assert_eq!(refused, says);
    assert_eq!(store.events(id).unwrap().len(), events);

    fire(&mut store, Trigger::RetryAtLimit);
    let refused = store.decline_resume(id).unwrap_err().to_string();
    let says = "task 1 is queued and starts when it is its turn, so nothing was changed; `nook \
                task drop 1` cancels it";
    assert_eq!(refused, says);
}
