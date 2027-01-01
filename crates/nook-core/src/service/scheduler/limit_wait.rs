//! Letting a task wait for a person instead of the end of a limit, see
//! [`crate::records::limit_wait`].

use super::Scheduler;
use crate::Error;
use crate::records::task::{Task, TaskId};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Nook then does not resume the task by itself after its limit. A person can still do
    /// everything with it.
    pub(crate) async fn decline_resume(
        &self,
        project: ProjectName,
        id: TaskId,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            // The start of a run is recorded under this lock too, so only one of the two happens.
            let _running = this.running();
            this.open_store(&project)?.decline_resume(id)
        })
        .await
    }
}
