use std::future::ready;
use std::pin::pin;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tokio::time::{Instant, sleep, timeout};

use super::{Interruption, lasting};
use crate::records::store::fixture::{Fixture, created};
use crate::records::store::kept::StopOf;

async fn is_complete<T>(future: impl Future<Output = T>) -> bool {
    tokio::select! {
        biased;
        _ = future => true,
        () = ready(()) => false,
    }
}

#[tokio::test]
async fn a_stop_that_was_for_the_conversation_does_not_reach_the_checks_and_the_next_one_does() {
    let mut store = Fixture::new().open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let interruption = Interruption::default();
    let waits = interruption.requested();

    interruption.ends_with_conversation(&mut store, &task);
    assert!(!is_complete(interruption.conversation_stopped()).await);
    assert!(!is_complete(interruption.requested()).await);

    assert!(interruption.stop_task(|| store.keep_stop(StopOf::User, |_| true)));
    assert!(is_complete(interruption.requested()).await);
    assert!(is_complete(waits).await, "also if somebody waits already");
    assert!(!is_complete(interruption.conversation_stopped()).await);

    interruption.ends_with_conversation(&mut store, &task);
    assert!(!is_complete(interruption.requested()).await);
    assert_eq!(interruption.conversation_stopped().await, task);
    assert_eq!(store.kept(task.id).unwrap().stopped, None);

    assert!(!interruption.stop_task(|| false));
    assert!(!is_complete(interruption.requested()).await);

    assert!(interruption.stop_task(|| true));
    assert!(is_complete(interruption.requested()).await);
    assert!(!is_complete(interruption.conversation_stopped()).await);
}

/// If the stop was not remembered, the next daemon would say that the run ended unexpectedly.
#[test]
fn a_daemon_that_stops_is_remembered_whatever_the_user_stopped_before_or_after() {
    for (first, then) in [
        (StopOf::User, StopOf::Daemon),
        (StopOf::Daemon, StopOf::User),
    ] {
        let mut store = Fixture::new().open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let interruption = Interruption::default();
        for by in [first, then] {
            let mut keep = || store.keep_stop(by, |_| true);
            let is_kept = match by {
                StopOf::User => interruption.stop_task(keep),
                StopOf::Daemon => keep(),
            };
            assert!(is_kept, "{first:?}");
        }

        interruption.ends_with_conversation(&mut store, &task);

        assert!(!interruption.is_requested(), "{first:?}");
        let kept = store.kept(task.id).unwrap().stopped;
        assert_eq!(kept, Some(StopOf::Daemon), "{first:?}");
    }
}

#[tokio::test]
async fn a_stop_of_the_whole_project_is_for_the_checks_too() {
    let mut store = Fixture::new().open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    for stops_task_too in [false, true] {
        let interruption = Interruption::default();
        Interruption::stop_with_project(&[&interruption], || {
            store.keep_stop(StopOf::User, |_| true);
        });
        if stops_task_too {
            interruption.stop_task(|| true);
        }

        interruption.ends_with_conversation(&mut store, &task);

        assert!(is_complete(interruption.requested()).await);
        let kept = store.kept(task.id).unwrap().stopped;
        assert_eq!(kept, Some(StopOf::User), "{stops_task_too}");
    }
}

/// If the stop was not kept, the daemon after a crash would go on with what the user stopped.
#[test]
fn a_stop_that_comes_as_the_conversation_ends_is_kept_if_the_checks_are_told_of_it() {
    for stops_project in [false, true] {
        let fixture = Fixture::new();
        let (mut store, mut of_run) = (fixture.open(), fixture.open());
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let interruption = Interruption::default();
        interruption.stop_task(|| store.keep_stop(StopOf::User, |_| true));

        thread::scope(|threads| {
            let (ends, ended) = mpsc::channel();
            let (run, checked) = (interruption.clone(), &task);
            let keep = || {
                let is_kept = store.keep_stop(StopOf::User, |_| true);
                threads.spawn(move || {
                    run.ends_with_conversation(&mut of_run, checked);
                    let _ = ends.send(());
                });
                let _ = ended.recv_timeout(Duration::from_millis(300));
                is_kept
            };
            if stops_project {
                Interruption::stop_with_project(&[&interruption], || {
                    keep();
                });
            } else {
                assert!(interruption.stop_task(keep));
            }
        });

        let is_kept = store.kept(task.id).unwrap().stopped.is_some();
        assert_eq!(is_kept, interruption.is_requested(), "{stops_project}");
        assert_eq!(is_kept, stops_project);
    }
}

#[tokio::test]
async fn a_run_is_told_of_no_stop_of_another_one() {
    let (one, other) = (Interruption::default(), Interruption::default());
    assert!(one.is_of_same_run(&one.clone()));
    assert!(!one.is_of_same_run(&other));

    one.clone().stop_task(|| true);

    assert!(one.is_requested());
    assert!(!other.is_requested());
}

#[tokio::test(start_paused = true)]
async fn a_stop_that_was_heard_can_be_awaited_again() {
    const MOMENT: Duration = Duration::from_secs(5);
    let mut cancel = pin!(lasting(sleep(MOMENT)));
    let began = Instant::now();
    timeout(Duration::from_millis(1), cancel.as_mut())
        .await
        .unwrap_err();
    for _ in 0..3 {
        cancel.as_mut().await;
        assert_eq!(began.elapsed(), MOMENT);
    }
}
