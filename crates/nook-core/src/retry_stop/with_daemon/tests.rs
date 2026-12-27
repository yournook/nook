//! That each step of a run waits is tested with steps that run, in
//! `scheduler/next_start/tests/with_daemon.rs`.

use std::future::{pending, ready};
use std::pin::pin;

use tokio::time::{Instant, sleep, timeout};

use super::*;
use crate::retry_stop::FAILURES_IN_A_ROW;
use crate::store::Stores;
use crate::store::fixture::{Fixture, created};
use crate::task::TaskState;
use crate::task::event::samples::sample_limit;
use crate::transition::Trigger;

const A_BIT: Duration = Duration::from_millis(1);

/// A bit less than [`MOMENT`].
const NEARLY: Duration = Duration::from_millis(4_999);

fn change(from: TaskState, trigger: Trigger) -> StateChanged {
    StateChanged::new(from, trigger, "test".to_owned()).unwrap()
}

fn fire(store: &mut EventStore, id: TaskId, trigger: Trigger) {
    let state = store.task(id).unwrap().state;
    store.change_state(id, change(state, trigger)).unwrap();
}

/// A project in which one more failure stops the automatic retries, and a task whose agent runs
/// after `start`. The store is one of those of the daemon.
fn runs_after(start: Trigger) -> ((Fixture, Stores), EventStore, TaskId) {
    let fixture = Fixture::new();
    let stores = Stores::new(fixture.nook.clone());
    let mut store = stores.create(&fixture.project).unwrap();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    fire(&mut store, id, Trigger::PreparationFailed);
    for _ in 1..FAILURES_IN_A_ROW {
        fire(&mut store, id, Trigger::AutoRetry);
        fire(&mut store, id, Trigger::PreparationFailed);
    }
    fire(&mut store, id, start);
    fire(&mut store, id, Trigger::PreparationSucceeded);
    ((fixture, stores), store, id)
}

/// Who stops something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Nobody,
    /// The daemon, which stops. It has not come to keep that for the project.
    Daemon,
    /// A person, who stops the task.
    Person,
}

/// What Nook makes of an agent that failed.
#[derive(Debug, PartialEq, Eq)]
struct Judged {
    stopped_too: bool,
    waited: Duration,
    /// Whether it counts as an automatic retry that failed.
    counts: bool,
}

/// What Nook makes of an automatic retry that ends as `ends` says if it is stopped `after` that.
async fn judged(ends: StateChanged, by: By, after: Duration) -> Judged {
    let ((fixture, stores), mut store, id) = runs_after(Trigger::AutoRetry);
    let mut other = stores.open(&fixture.project).unwrap();
    let supervisor = Supervisor::new();
    let (tell, told) = tokio::sync::oneshot::channel::<()>();
    let began = Instant::now();
    let settles = async {
        let cancel = async {
            if told.await.is_err() {
                pending::<()>().await;
            }
        };
        let stopped_too = settle(&supervisor, &mut store, id, &ends, cancel).await;
        (stopped_too, began.elapsed())
    };
    let stops = async {
        sleep(after).await;
        match by {
            By::Nobody => drop(tell),
            By::Daemon => supervisor.shutdown().await.unwrap(),
            By::Person => {
                // In this order, as the scheduler does.
                other.keep_stop(StopOf::User, |of| of == id);
                // Nobody waits anymore if that was over.
                let _ = tell.send(());
            }
        }
    };
    let ((stopped_too, waited), ()) = tokio::join!(settles, stops);
    store.change_state(id, ends).unwrap();
    Judged {
        stopped_too,
        waited,
        counts: store.retry_stop().unwrap().is_some(),
    }
}

/// Whatever failed: nothing about the end says that a signal was the cause.
#[tokio::test(start_paused = true)]
async fn a_failure_counts_unless_the_daemon_stops_right_after() {
    let stopped = |waited| Judged {
        stopped_too: true,
        waited,
        counts: false,
    };
    let failed = |waited| Judged {
        stopped_too: false,
        waited,
        counts: true,
    };
    for trigger in [Trigger::AgentFailed, Trigger::AgentTimedOut] {
        let judged = |by, after| judged(change(TaskState::Running, trigger), by, after);
        for after in [A_BIT, NEARLY] {
            assert_eq!(judged(By::Daemon, after).await, stopped(after));
            assert_eq!(judged(By::Person, after).await, failed(after), "{trigger}");
        }
        for by in [By::Nobody, By::Daemon, By::Person] {
            let late = judged(by, MOMENT + A_BIT).await;
            assert_eq!(late, failed(MOMENT), "{trigger} {by:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_end_that_does_not_count_is_not_waited_for() {
    let running = |trigger| change(TaskState::Running, trigger);
    for ends in [
        running(Trigger::AgentSucceeded),
        running(Trigger::Interrupted),
        running(Trigger::AgentFailed).with_usage_limit(Some(sample_limit())),
    ] {
        let judged = judged(ends, By::Daemon, A_BIT).await;
        assert_eq!(judged.waited, Duration::ZERO);
        assert!(!judged.stopped_too && !judged.counts);
    }
}

/// The daemon keeps its stop for one project after the other, and the agent ends meanwhile.
#[tokio::test(start_paused = true)]
async fn an_end_while_the_daemon_stops_does_not_count_before_the_stop_is_kept_for_the_project() {
    let (_fixture, mut store, id) = runs_after(Trigger::AutoRetry);
    let supervisor = Supervisor::new();
    supervisor.shutdown().await.unwrap();
    let ends = change(TaskState::Running, Trigger::AgentFailed);
    let began = Instant::now();
    // Also if a person stops the task at the same moment.
    assert!(settle(&supervisor, &mut store, id, &ends, ready(())).await);
    assert_eq!(began.elapsed(), Duration::ZERO);
    assert_eq!(store.kept(id).unwrap().stopped, Some(StopOf::Daemon));
    store.change_state(id, ends).unwrap();
    assert_eq!(store.retry_stop().unwrap(), None);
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

/// The next daemon records then that the last one crashed, and that does not count.
#[tokio::test(start_paused = true)]
async fn a_daemon_that_is_killed_while_it_waits_has_kept_nothing() {
    let ((fixture, _), mut store, id) = runs_after(Trigger::AutoRetry);
    let (supervisor, ends) = (
        Supervisor::new(),
        change(TaskState::Running, Trigger::AgentFailed),
    );
    let settles = settle(&supervisor, &mut store, id, &ends, pending());
    timeout(NEARLY, settles).await.unwrap_err();
    drop(store);

    let mut next = fixture.open();
    let kept = next.kept(id).unwrap();
    assert_eq!((kept.stopped, kept.ended), (None, None));
    fire(&mut next, id, Trigger::DaemonCrashed);
    assert_eq!(next.retry_stop().unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn a_stop_that_was_heard_can_be_awaited_again() {
    let mut cancel = pin!(lasting(sleep(MOMENT)));
    let began = Instant::now();
    timeout(A_BIT, cancel.as_mut()).await.unwrap_err();
    for _ in 0..3 {
        cancel.as_mut().await;
        assert_eq!(began.elapsed(), MOMENT);
    }
}
