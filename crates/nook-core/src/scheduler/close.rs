//! Closing the scheduler of a daemon that stops in order.
//!
//! Every step has a few seconds to record how it ended, and some need longer: they compare what
//! changed, or wait for a lock. The daemon then goes without them, and to the next one they would
//! look like tasks of a daemon that crashed, which go on by themselves. So this is kept first, for
//! all of them at once, whatever step each is in.

use tokio::task::JoinSet;
use tokio::time::timeout;

use super::Scheduler;
use crate::error::describe;
use crate::project::Registry;
use crate::recovery::kept::StopOf;
use crate::supervisor::GRACE;

impl Scheduler {
    /// Like [`close`](Self::close), and keeps that the daemon stops the tasks that are active, for
    /// the [recovery](crate::recovery) of those that do not end in time. Has to come before anything
    /// of them is stopped.
    pub(crate) async fn close_in_order(&self) -> JoinSet<()> {
        // First, so that no task becomes active after the others were looked for.
        let running = self.close();
        let kept = self.blocking(Self::keep_stop_of_all);
        if timeout(GRACE, kept).await.is_err() {
            tracing::warn!("could not keep in time that the daemon stops the tasks");
        }
        running
    }

    /// The tasks are those that the stores say are active, and not only those that run: one whose
    /// end could not be recorded is there too.
    fn keep_stop_of_all(&self) {
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(error, "could not keep that the daemon stops the tasks");
                return;
            }
        };
        for project in registry.projects() {
            if !self.0.nook.database(&project.name).exists() {
                continue;
            }
            match self.open_store(&project.name) {
                Ok(mut store) => store.keep_stop(StopOf::Daemon, |_| true),
                Err(error) => tracing::warn!(
                    project = project.name.as_str(),
                    error = describe(&error),
                    "could not keep that the daemon stops the tasks"
                ),
            }
        }
    }
}
