use std::process::Stdio;

use nook_test_support::live_processes_in_group;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use super::*;
use crate::event::StateChanged;
use crate::retry_stop::FAILURES_IN_A_ROW;
use crate::step::{self, StepCommand};
use crate::store::fixture::{Fixture, created};
use crate::transition::Trigger;

const SIGTERM: i32 = 15;
const A_BIT: Duration = Duration::from_millis(1);

/// A bit less than [`MOMENT`].
const NEARLY: Duration = Duration::from_millis(4_999);

fn fire(store: &mut EventStore, id: TaskId, trigger: Trigger) {
    let state = store.task(id).unwrap().state;
    let change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
    store.change_state(id, change).unwrap();
}

/// A project in which one more failure stops the automatic retries, and a task whose agent runs
/// after `start`.
fn runs_after(start: Trigger) -> (Fixture, EventStore, TaskId) {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    fire(&mut store, id, Trigger::PreparationFailed);
    for _ in 1..FAILURES_IN_A_ROW {
        fire(&mut store, id, Trigger::AutoRetry);
        fire(&mut store, id, Trigger::PreparationFailed);
    }
    fire(&mut store, id, start);
    fire(&mut store, id, Trigger::PreparationSucceeded);
    (fixture, store, id)
}

/// As the system reports a process that `signal` ended.
fn killed(signal: i32) -> End {
    End::Exited(ExitStatus::from_raw(signal))
}

fn exited(code: i32) -> End {
    End::Exited(ExitStatus::from_raw(code << 8))
}

/// What Nook makes of an agent that ended.
#[derive(Debug, PartialEq, Eq)]
struct Judged {
    stopped_too: bool,
    waited: Duration,
    /// Whether it counts as an automatic retry that failed.
    counts: bool,
}

/// What Nook makes of the `end` of the agent of an automatic retry if the daemon begins to stop
/// `after` that.
async fn judged(end: Result<End, Error>, after: Option<Duration>) -> Judged {
    let (_fixture, mut store, id) = runs_after(Trigger::AutoRetry);
    let supervisor = Supervisor::new();
    let began = Instant::now();
    let looks = async {
        let stopped_too = stopped_too(&supervisor, &mut store, id, &end, false).await;
        (stopped_too, began.elapsed())
    };
    let stops = async {
        if let Some(after) = after {
            sleep(after).await;
            supervisor.shutdown().await.unwrap();
        }
    };
    let ((stopped_too, waited), ()) = tokio::join!(looks, stops);
    fire(&mut store, id, Trigger::AgentFailed);
    Judged {
        stopped_too,
        waited,
        counts: store.retry_stop().unwrap().is_some(),
    }
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_a_signal_ended_counts_unless_the_daemon_stops_right_after() {
    let stopped = |waited| Judged {
        stopped_too: true,
        waited,
        counts: false,
    };
    let crashed = Judged {
        stopped_too: false,
        waited: MOMENT,
        counts: true,
    };
    let killed = async |after| judged(Ok(killed(SIGTERM)), after).await;
    assert_eq!(killed(Some(A_BIT)).await, stopped(A_BIT));
    assert_eq!(killed(Some(NEARLY)).await, stopped(NEARLY));
    assert_eq!(killed(Some(MOMENT + A_BIT)).await, crashed);
    assert_eq!(killed(None).await, crashed);
}

#[tokio::test(start_paused = true)]
async fn only_an_end_that_can_come_from_a_signal_is_waited_for() {
    for (end, waits) in [
        (Ok(exited(1)), false),
        (Ok(exited(128)), false),
        (Ok(exited(129)), true),
        // A shell whose program got SIGTERM.
        (Ok(exited(128 + SIGTERM)), true),
        (Ok(exited(192)), true),
        (Ok(exited(193)), false),
        // As ssh and many scripts say that they failed.
        (Ok(exited(255)), false),
        (Ok(End::TimedOut), false),
        (Err(Error::other("test")), false),
    ] {
        let what = format!("{end:?}");
        let judged = judged(end, Some(A_BIT)).await;
        assert_eq!(judged.stopped_too, waits, "{what}");
        assert_eq!(judged.waited.is_zero(), !waits, "{what}");
        assert_eq!(judged.counts, !waits, "{what}");
    }
}

/// The daemon keeps its stop for one project after the other, and the agent ends meanwhile.
#[tokio::test(start_paused = true)]
async fn an_end_while_the_daemon_stops_does_not_count_before_the_stop_is_kept_for_the_project() {
    for end in [killed(SIGTERM), exited(1)].map(Ok) {
        let (_fixture, mut store, id) = runs_after(Trigger::AutoRetry);
        let began = Instant::now();
        assert!(stopped_too(&Supervisor::new(), &mut store, id, &end, true).await);
        assert_eq!(began.elapsed(), Duration::ZERO);
        fire(&mut store, id, Trigger::AgentFailed);
        assert_eq!(store.retry_stop().unwrap(), None, "{end:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_run_that_does_not_count_anyway_is_judged_at_once() {
    for is_stopping in [false, true] {
        let (_fixture, mut store, id) = runs_after(Trigger::Retry);
        let began = Instant::now();
        let end = Ok(killed(SIGTERM));
        let stopped = stopped_too(&Supervisor::new(), &mut store, id, &end, is_stopping).await;
        assert_eq!(stopped, is_stopping);
        assert_eq!(began.elapsed(), Duration::ZERO);
        assert_eq!(store.kept(id).unwrap().stopped, None);
    }
}

#[tokio::test(start_paused = true)]
async fn a_task_that_cannot_be_read_can_be_an_automatic_retry() {
    let (_fixture, mut store, id) = runs_after(Trigger::Retry);
    let gone = "ALTER TABLE events RENAME TO gone";
    store.conn().execute_batch(gone).unwrap();
    store.task(id).unwrap_err();
    let began = Instant::now();
    let (supervisor, end) = (Supervisor::new(), Ok(killed(SIGTERM)));
    assert!(!stopped_too(&supervisor, &mut store, id, &end, false).await);
    assert_eq!(began.elapsed(), MOMENT);
}

/// The next daemon records then that the last one crashed, and that does not count.
#[tokio::test(start_paused = true)]
async fn a_daemon_that_is_killed_while_it_waits_has_kept_nothing() {
    let (fixture, mut store, id) = runs_after(Trigger::AutoRetry);
    let (supervisor, end) = (Supervisor::new(), Ok(killed(SIGTERM)));
    let looks = stopped_too(&supervisor, &mut store, id, &end, false);
    timeout(NEARLY, looks).await.unwrap_err();
    drop(store);

    let mut next = fixture.open();
    let kept = next.kept(id).unwrap();
    assert_eq!((kept.stopped, kept.ended), (None, None));
    fire(&mut next, id, Trigger::DaemonCrashed);
    assert_eq!(next.retry_stop().unwrap(), None);
}

/// The step is killed by a real signal, and the daemon hears of its own only after that.
#[tokio::test]
async fn a_step_says_that_the_daemon_stops_if_that_comes_right_after_its_signal() {
    let (_fixture, mut store, id) = runs_after(Trigger::AutoRetry);
    let supervisor = Supervisor::new();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "kill -TERM $$"]).env_clear();
    let output = [Stdio::null(), Stdio::null()];
    let mut command = StepCommand::without_logs("test", command, output);
    let (tell, told) = oneshot::channel();
    command.started = Some(tell);
    let stops = async {
        let pgid = told.await.unwrap();
        while !live_processes_in_group(pgid).is_empty() {
            sleep(A_BIT).await;
        }
        supervisor.shutdown().await.unwrap();
    };
    let never = std::future::pending();
    let runs = step::run(&supervisor, &mut store, id, command, 12 * MOMENT, never);

    let (ended, ()) = tokio::join!(runs, stops);

    let ended = ended.unwrap();
    assert!(ended.daemon_stopping);
    let end = ended.end.unwrap();
    assert!(matches!(end, End::Exited(status) if status.signal() == Some(SIGTERM)));
    assert_eq!(store.kept(id).unwrap().stopped, Some(StopOf::Daemon));
}
