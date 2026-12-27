//! Telling an agent or a gate that crashed from one that was stopped together with the daemon.
//!
//! When the computer shuts down, the system sends SIGTERM to every process at the same time. The
//! end of an agent can be known before the daemon has looked at its own signal. That end says
//! nothing about what is outside of the tasks, and with enough of them at once, the automatic retries
//! would be stopped for nothing.
//!
//! So Nook waits a [`MOMENT`] after an automatic retry whose step was ended by a signal, before it
//! keeps or records anything about that. If the daemon begins to stop by then, the step was stopped
//! with it. If not, the step crashed, and that counts. A daemon that is killed in that time has
//! recorded nothing, and the next one finds a run that the crash of the daemon ended, which does not
//! count either.

use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::time::Duration;

use tokio::time::timeout;

use crate::Error;
use crate::recovery::kept::StopOf;
use crate::step::End;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::TaskId;

/// How long the daemon can take to begin its stop after the same signal. A computer that shuts down
/// is busy, and the few automatic retries that crash can wait.
pub(crate) const MOMENT: Duration = Duration::from_secs(5);

/// Whether the step of the task `id` that ended with `end` may have been stopped together with the
/// daemon. `is_stopping` is whether the daemon was stopping by then. If so, that is kept for an
/// automatic retry before anything about the end is: the scheduler does it for one project after the
/// other, and may not have come to this one.
pub(crate) async fn stopped_too(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    end: &Result<End, Error>,
    is_stopping: bool,
) -> bool {
    // If nobody can tell, it can be one.
    let is_another = store.task(id).is_ok_and(|task| !task.retries.began_last());
    if is_another {
        return is_stopping;
    }
    let by_signal = matches!(end, Ok(End::Exited(status)) if was_signaled(*status));
    let stops = is_stopping || (by_signal && timeout(MOMENT, supervisor.stopping()).await.is_ok());
    if stops {
        store.keep_stop(StopOf::Daemon, |of| of == id);
    }
    stops
}

/// Whether a signal ended the process, or a program that it ran: a shell then exits with 128 and
/// the number of the signal, of which there are 64.
fn was_signaled(status: ExitStatus) -> bool {
    status.signal().is_some() || matches!(status.code(), Some(129..=192))
}

#[cfg(test)]
mod tests;
