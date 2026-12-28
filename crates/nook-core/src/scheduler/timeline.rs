//! The [history](crate::timeline) of a task.

use super::Scheduler;
use crate::Error;
use crate::project::{ProjectName, Registry};
use crate::task::TaskId;
use crate::timeline::Timeline;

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
