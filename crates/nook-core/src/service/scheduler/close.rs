//! Closing the scheduler of a daemon that stops in order.
//!
//! Every step has a few seconds to record how it ended, and some need longer. To the next daemon
//! they would look like tasks of a daemon that crashed, which go on by themselves. So the stop is
//! kept first, for all of them at once.

use tokio::task::JoinSet;
use tokio::time::timeout;

use super::Scheduler;
use crate::Error;
use crate::records::store::kept::StopOf;
use crate::repository::project::{ProjectName, Registry};
use crate::system::error::describe;
use crate::system::paths::has_database;
use crate::system::supervisor::GRACE;

impl Scheduler {
    /// Has to come after [`close`](Self::close), so that no other task becomes active, and before
    /// anything of the tasks is stopped.
    ///
    /// All projects are done at the same time, because another program can hold the lock of one
    /// database for longer than there is time.
    pub(crate) async fn keep_that_the_daemon_stops(&self) {
        let kept = async {
            let registry = self.blocking(|this| Registry::load(&this.0.nook)).await;
            let registry = match registry {
                Ok(registry) => registry,
                Err(error) => {
                    let error = describe(&error);
                    tracing::warn!(error, "could not keep that the daemon stops the tasks");
                    return;
                }
            };
            let mut projects = JoinSet::new();
            for project in registry.projects() {
                let this = self.clone();
                projects.spawn_blocking(move || {
                    if let Err(error) = this.keep_stop_of_all(&project.name) {
                        let (project, error) = (project.name.as_str(), describe(&error));
                        tracing::warn!(
                            project,
                            error,
                            "could not keep that the daemon stops the tasks"
                        );
                    }
                });
            }
            projects.join_all().await;
        };
        if timeout(GRACE, kept).await.is_err() {
            tracing::warn!("could not keep in time that the daemon stops the tasks");
        }
    }

    /// Asks the store which tasks are active, because one whose end could not be recorded is active
    /// there although it does not run.
    fn keep_stop_of_all(&self, project: &ProjectName) -> Result<(), Error> {
        if has_database(&self.0.nook, project)? {
            self.open_store(project)?
                .keep_stop(StopOf::Daemon, |_| true);
        }
        Ok(())
    }
}
