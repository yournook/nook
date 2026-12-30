//! Deleting the logs of closed tasks.

#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::fs;
use std::io::ErrorKind;

use super::Scheduler;
use crate::Error;
use crate::records::task::TaskId;
use crate::records::task_log;
use crate::repository::project::{ProjectName, Registry};
use crate::system::lock::ProjectLock;

/// How many closed tasks of a project keep their logs and their diff. Those that were closed
/// before them lose both, so that the files of a project do not grow for ever.
const KEPT: usize = 20;

impl Scheduler {
    /// Deletes the logs and the diffs of all closed tasks of `project` but the [`KEPT`] that were
    /// closed last. If something else has the lock of the project, the next look does it.
    pub(super) fn delete_old_logs(&self, project: &ProjectName) -> Result<(), Error> {
        let nook = &self.0.nook;
        // A retry of a dropped task takes the lock too.
        let Some(_lock) = ProjectLock::try_acquire(&nook.project_lock(project))? else {
            return Ok(());
        };
        let mut closed = self.open_store(project)?.tasks()?;
        closed.retain(|task| task.state.is_closed());
        closed.sort_unstable_by_key(|task| Reverse(task.state_event));
        for task in closed.iter().skip(KEPT) {
            task_log::delete(&nook.task_logs(project, task.id))?;
            let diff = nook.task_diff(project, task.id);
            match fs::remove_file(&diff) {
                Err(source) if source.kind() != ErrorKind::NotFound => {
                    let what = format!("could not delete {}", diff.display());
                    return Err(Error::failed(what, source));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Deletes the logs of task `id`, or of every closed task of `project` if
    /// `id` is `None`. Returns the tasks that had logs, ordered by ID. The
    /// recorded events are kept.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if the task `id` is not Cleaned or
    /// Dropped, if a directory cannot be deleted, and if the event store cannot be read.
    pub async fn delete_logs(
        &self,
        project: ProjectName,
        id: Option<TaskId>,
    ) -> Result<Vec<TaskId>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let nook = self.0.nook.clone();
        let name = project.clone();
        self.with_store(&project, move |store| {
            // A retry of a dropped task takes the lock too, so no process writes to
            // the logs of a task that is closed here.
            let _lock = ProjectLock::acquire(&nook.project_lock(&name))?;
            let closed = if let Some(id) = id {
                let state = store.task(id)?.state;
                if !state.is_closed() {
                    return Err(Error::other(format!(
                        "task {id} is {state}; only the logs of a cleaned or dropped task can be \
                         deleted"
                    )));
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
