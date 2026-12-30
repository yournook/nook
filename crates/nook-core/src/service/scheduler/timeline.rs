//! The [history](crate::records::timeline) of a task.

use super::Scheduler;
use crate::Error;
use crate::records::task::TaskId;
use crate::records::timeline::Timeline;
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// When and why the task stopped and started again.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, or the event store cannot be read.
    pub(crate) async fn timeline(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<Timeline, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        self.with_store(project, move |store| store.timeline(id))
            .await
    }
}
