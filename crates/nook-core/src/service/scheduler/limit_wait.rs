//! Letting a task wait for a person instead of the end of a limit, see
//! [`crate::records::limit_wait`]. Its resume once that is over is in [`super::next_start`].

use super::Scheduler;
use crate::Error;
use crate::records::task::{Task, TaskId};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Keeps Nook from resuming the task by itself after the limit at which its agent stopped.
    /// Returns the task as it is then. A person can still do everything with it.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and as
    /// [`EventStore::decline_resume`](crate::records::store::EventStore::decline_resume) does.
    pub(crate) async fn decline_resume(
        &self,
        project: ProjectName,
        id: TaskId,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            // The start of a run is recorded under it too, so either that is first and this is
            // refused, or the start finds that the task does not wait anymore.
            let _running = this.running();
            this.open_store(&project)?.decline_resume(id)
        })
        .await
    }
}
