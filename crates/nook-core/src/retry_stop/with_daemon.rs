//! Telling an automatic retry that failed by itself from one that was stopped with the daemon.
//!
//! When the computer shuts down, the system sends SIGTERM to every process at the same time. The
//! end of an agent can be known before the daemon has looked at its own signal, and an agent that
//! handles the signal exits with a code like any other. That end says nothing about what is outside
//! of the tasks, and with enough of them at once, the automatic retries would be stopped for nothing.
//!
//! So Nook waits a [`MOMENT`] before it keeps or records anything about the failure of an automatic
//! retry, whatever failed. If the daemon begins to stop by then, the run was stopped with it. If
//! not, it failed by itself, and that counts. A person who stops the task meanwhile ends the wait:
//! the run had failed before that, so it counts too. A daemon that is killed in that time has
//! recorded nothing, and the next one finds a run that the crash of the daemon ended, which does not
//! count either.

use std::future::poll_fn;
use std::task::{Poll, ready};
use std::time::Duration;

use tokio::time::sleep;

use super::RunEnd;
use crate::event::StateChanged;
use crate::recovery::kept::StopOf;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::TaskId;

/// How long the daemon can take to begin its stop after the same signal. A computer that shuts down
/// is busy, and the few automatic retries that fail can wait.
pub(crate) const MOMENT: Duration = Duration::from_secs(5);

/// Whether the run of the task `id` is an automatic retry that was stopped with the daemon, although
/// one of its steps just failed. If so, that is kept before anything about the failure is: the
/// scheduler does it for one project after the other, and may not have come to this one.
///
/// This waits until that is known, or until somebody stops the task, which completes `cancel`.
pub(crate) async fn stopped_too(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    cancel: impl Future<Output = ()>,
) -> bool {
    // If nobody can tell, it can be one.
    if { store.task(id) }.is_ok_and(|task| !task.retries.began_last()) {
        return false;
    }
    #[cfg(test)]
    supervisor.waited_for.send_modify(|times| *times += 1);
    let stops = tokio::select! {
        biased;
        () = supervisor.stopping() => true,
        () = cancel => false,
        () = sleep(MOMENT) => false,
    };
    if stops {
        store.keep_stop(StopOf::Daemon, |of| of == id);
    }
    stops
}

/// Like [`stopped_too`], for a run that is to end as `ends` says. Nothing waits unless that would
/// count as a failure. Whatever is kept or recorded about the end after this is right about that by
/// itself, also if somebody stops the task from now on.
pub(crate) async fn settle(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    ends: &StateChanged,
    cancel: impl Future<Output = ()>,
) -> bool {
    if ends.run_end != Some(RunEnd::Failed) {
        return false;
    }
    store.note_failed(id);
    let stopped = stopped_too(supervisor, store, id, cancel).await;
    if stopped {
        store.forget_failed(id);
    }
    stopped
}

/// `cancel`, which can be awaited again once it has completed, and then completes at once.
pub(crate) fn lasting(cancel: impl Future<Output = ()>) -> impl Future<Output = ()> {
    let mut left = Some(Box::pin(cancel));
    poll_fn(move |context| {
        if let Some(cancel) = &mut left {
            ready!(cancel.as_mut().poll(context));
            left = None;
        }
        Poll::Ready(())
    })
}

#[cfg(test)]
mod tests;
