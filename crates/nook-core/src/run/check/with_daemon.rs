//! When the computer shuts down, the system sends SIGTERM to every process at the same time. The
//! end of a gate can be known before the daemon has looked at its own signal, and a program that
//! handles the signal exits with a code like any other. In an automatic retry, that result would
//! end the task for good. So nook waits a [`MOMENT`] before it records that such a gate failed.

use std::time::Duration;

use tokio::time::sleep;

use crate::records::store::EventStore;
use crate::records::store::kept::StopOf;
use crate::records::task::TaskId;
use crate::system::supervisor::Supervisor;

pub(crate) const MOMENT: Duration = Duration::from_secs(5);

/// Whether this run is an automatic retry that was stopped with the daemon, although its gate just
/// failed. If so, that is kept before anything else is: the scheduler does it for one project after
/// the other, and may not have come to this one.
///
/// This waits until that is known, or until `cancel` completes.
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
