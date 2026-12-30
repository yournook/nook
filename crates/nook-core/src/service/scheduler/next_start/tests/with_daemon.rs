//! Tests of a gate of an automatic retry that waits after a failure until it is known whether the
//! daemon stops too, see [`crate::run::check::with_daemon`]. It really runs, and each test goes on
//! only once the wait has begun.

use nook_protocol::event::CheckOutcome;

use super::*;
use crate::run::check::with_daemon::MOMENT;

const FAILS: &str = "[[gate]]\nname = \"test\"\ncommand = \"false\"\n";
const TO_REVIEW: &str = "[[gate]]\nname = \"test\"\ncommand = \"false\"\non_fail = \"review\"\n";

/// The gate of the automatic retry of a task has failed, and waits. From here on, time passes only
/// while nothing else happens.
async fn waits(gate: &str) -> (App, TaskId) {
    let script = "[ -e again ] || { touch again; exit 1; }\necho x > a";
    let app = app(script, &format!("{RETRY}{gate}"));
    let failed = app.run_one().await;
    assert_eq!(failed.state, TaskState::Error, "{}", failed.reason);
    let mut waited_for = app.scheduler.supervisor().waited_for.subscribe();
    assert_eq!(*waited_for.borrow(), 0, "the first run was no retry");
    app.start_as(failed.id, failed.next_start().unwrap()).await;
    tokio::select! {
        waits = waited_for.wait_for(|times| *times > 0) => drop(waits.unwrap()),
        ended = app.ended(failed.id) => panic!("it did not wait: {}", ended.reason),
    }
    // At once, so that a slow computer does not use the wait up.
    tokio::time::pause();
    assert_eq!(app.task(failed.id).state, TaskState::Verifying);
    (app, failed.id)
}

fn outcomes(app: &App, id: TaskId) -> Vec<CheckOutcome> {
    let checks = app.open_store().history(id).unwrap().checks;
    checks.iter().map(|check| check.result.outcome).collect()
}

/// Otherwise the same gate would have failed twice, which ends the retries.
#[tokio::test]
async fn a_gate_of_an_automatic_retry_that_fails_right_before_the_daemon_stops_has_no_result() {
    for gate in [FAILS, TO_REVIEW] {
        let (app, id) = waits(gate).await;

        // The daemon has not come to keep that for this project.
        let mut running = app.scheduler.close();
        app.scheduler.supervisor().shutdown().await.unwrap();
        let ends = async { while running.join_next().await.is_some() {} };
        timeout(DEADLINE, ends).await.expect("it ends");

        let task = app.task(id);
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert_eq!(outcomes(&app, id), []);
        // As after any other stop of the daemon.
        assert_eq!(task.next_start(), None);
        tokio::time::resume();
    }
}

/// A stop that is not noticed takes the whole wait.
#[tokio::test]
async fn a_person_who_stops_a_task_that_waits_ends_the_wait() {
    for gate in [FAILS, TO_REVIEW] {
        let (app, id) = waits(gate).await;
        let began = Instant::now();

        let stopped = app.stop(id).await;

        let took = began.elapsed();
        assert!(took < MOMENT, "{took:?}");
        assert_eq!(stopped.next_start(), None);
        tokio::time::resume();
    }
}

#[tokio::test]
async fn a_failure_of_an_automatic_retry_is_recorded_once_the_wait_is_over() {
    for (gate, state) in [
        (FAILS, TaskState::Failed),
        (TO_REVIEW, TaskState::NeedsReview),
    ] {
        let (app, id) = waits(gate).await;
        assert_eq!(outcomes(&app, id), []);

        let ended = app.ended(id).await;

        assert_eq!(ended.state, state, "{}", ended.reason);
        assert_eq!(outcomes(&app, id), [CheckOutcome::Failed]);
        tokio::time::resume();
    }
}
