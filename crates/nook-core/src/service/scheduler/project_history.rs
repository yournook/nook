//! The [history](nook_protocol::project_history) of a project.

use nook_protocol::project_history::ProjectHistory;

use super::Scheduler;
use crate::Error;
use crate::records::store::EventStore;
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// When and why the project was stopped and started, and its automatic retries. Empty for one
    /// without a database.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, or the event store cannot be read.
    pub(crate) async fn project_history(
        &self,
        project: &ProjectName,
    ) -> Result<ProjectHistory, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        self.with_store(project, EventStore::project_history).await
    }
}
