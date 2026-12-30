//! That a gate of a run that really runs waits is tested in
//! `service/scheduler/next_start/tests/with_daemon.rs`.

use std::future::pending;

use nook_protocol::event::StateChanged;
use tokio::time::Instant;

use super::*;
use crate::records::store::fixture::{Fixture, created};
use crate::records::transition::Trigger;

const A_BIT: Duration = Duration::from_millis(1);

/// A bit less than [`MOMENT`].
const NEARLY: Duration = Duration::from_millis(4_999);

/// A task whose agent runs after `start`.
fn runs_after(start: Trigger) -> (Fixture, EventStore, TaskId) {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    for trigger in [
        Trigger::PreparationFailed,
        start,
        Trigger::PreparationSucceeded,
    ] {
        let state = store.task(id).unwrap().state;
        let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        store.change_state(id, change).unwrap();
    }
    (fixture, store, id)
}

#[tokio::test(start_paused = true)]
async fn a_failure_counts_unless_the_daemon_stops_right_after() {
    for (after, by_daemon, stopped, waits) in [
        (A_BIT, true, true, A_BIT),
        (NEARLY, true, true, NEARLY),
        (MOMENT + A_BIT, true, false, MOMENT),
        // A person stops the task.
        (A_BIT, false, false, A_BIT),
        (MOMENT + A_BIT, false, false, MOMENT),
    ] {
        let (_fixture, mut store, id) = runs_after(Trigger::AutoRetry);
        let supervisor = Supervisor::new();
        let began = Instant::now();
        let stops = async {
            sleep(after).await;
            if by_daemon {
                supervisor.shutdown().await.unwrap();
            }
        };
        let cancel = async {
            sleep(after).await;
            if by_daemon {
                pending::<()>().await;
            }
        };
        let found = async {
            let found = stopped_too(&supervisor, &mut store, id, cancel).await;
            (found, began.elapsed())
        };
        let (found, ()) = tokio::join!(found, stops);
        assert_eq!(found, (stopped, waits), "{after:?} {by_daemon}");
        // The next daemon runs the gate again only if this is there.
        let kept = store.kept(id).unwrap().stopped;
        assert_eq!(kept, stopped.then_some(StopOf::Daemon), "{after:?}");
    }
}

/// Nobody has to wait for a run that a person started.
#[tokio::test(start_paused = true)]
async fn a_run_that_is_no_automatic_retry_is_judged_at_once() {
    let (_fixture, mut store, id) = runs_after(Trigger::Retry);
    let supervisor = Supervisor::new();
    supervisor.shutdown().await.unwrap();
    let began = Instant::now();
    assert!(!stopped_too(&supervisor, &mut store, id, pending()).await);
    assert_eq!(began.elapsed(), Duration::ZERO);
    assert_eq!(store.kept(id).unwrap().stopped, None);
}

#[tokio::test(start_paused = true)]
async fn a_task_that_cannot_be_read_can_be_an_automatic_retry() {
    let (_fixture, mut store, id) = runs_after(Trigger::Retry);
    let gone = "ALTER TABLE events RENAME TO gone";
    store.conn().execute_batch(gone).unwrap();
    store.task(id).unwrap_err();
    let began = Instant::now();
    assert!(!stopped_too(&Supervisor::new(), &mut store, id, pending()).await);
    assert_eq!(began.elapsed(), MOMENT);
}
