//! Telling a gate that failed by itself from one that was stopped with the daemon.
//!
//! When the computer shuts down, the system sends SIGTERM to every process at the same time. The
//! end of a gate can be known before the daemon has looked at its own signal, and a program that
//! handles the signal exits with a code like any other. In an automatic retry, that result would
//! end the task for good: a gate that fails twice in a row, or in the last retry, is for a person.
//!
//! So Nook waits a [`MOMENT`] before it records that a gate of an automatic retry failed. If the
//! daemon begins to stop by then, the gate was stopped with it, and the next daemon runs it again.
//! A person who stops the task meanwhile ends the wait.

use std::time::Duration;

use tokio::time::sleep;

use crate::records::store::EventStore;
use crate::records::store::kept::StopOf;
use crate::records::task::TaskId;
use crate::system::supervisor::Supervisor;

/// How long the daemon can take to begin its stop after the same signal. A computer that shuts down
/// is busy, and the few automatic retries that fail can wait.
pub(crate) const MOMENT: Duration = Duration::from_secs(5);

/// Whether the run of the task `id` is an automatic retry that was stopped with the daemon, although
/// one of its gates just failed. If so, that is kept before anything else is: the scheduler does it
/// for one project after the other, and may not have come to this one.
///
/// This waits until that is known, or until somebody stops the task, which completes `cancel`.
pub(super) async fn stopped_too(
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

#[cfg(test)]
mod tests;
