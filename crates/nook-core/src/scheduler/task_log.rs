//! Deleting the logs of closed tasks.

use super::Scheduler;
use crate::Error;
use crate::lock::ProjectLock;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;
use crate::task_log::{self, TaskLogError};
use crate::task_run::with_store;

impl Scheduler {
    /// Deletes the logs of task `id`, or of every closed task of `project` if
    /// `id` is `None`. Returns the tasks that had logs, ordered by ID. The
    /// recorded events are kept.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there
    /// is no such project or task, [`TaskLogError::NotClosed`] if the task `id` is not
    /// Cleaned or Dropped, [`TaskLogError::DeleteTaskLogs`] if a directory cannot be
    /// deleted, and the errors of reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if deleting the logs panics.
    pub async fn delete_logs(
        &self,
        project: ProjectName,
        id: Option<TaskId>,
    ) -> Result<Vec<TaskId>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let nook = self.0.nook.clone();
        let name = project.clone();
        with_store(&self.0.nook, &project, move |store| {
            // A retry of a dropped task takes the lock too, so no process writes to
            // the logs of a task that is closed here.
            let _lock = ProjectLock::acquire(&nook.project_lock(&name))?;
            let closed = if let Some(id) = id {
                let state = store.task(id)?.state;
                if !state.is_closed() {
                    return Err(TaskLogError::NotClosed { id, state }.into());
                }
                vec![id]
            } else {
                let mut tasks = store.tasks()?;
                tasks.retain(|task| task.state.is_closed());
                tasks.into_iter().map(|task| task.id).collect()
            };
            let mut deleted = Vec::new();
            for id in closed {
                if task_log::delete(&nook.task_logs(&name, id))? {
                    deleted.push(id);
                }
            }
            Ok(deleted)
        })
        .await
    }
}
