//! Removing a project.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::project::{self, ProjectName, Registry};

impl Scheduler {
    /// Removes `project` from nook, as [`project::unregister`] does, unless one
    /// of its tasks is queued or active, or is being pushed.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project, if a task has not
    /// ended or is being pushed, and if the event store cannot be read or the registry
    /// not be written.
    ///
    /// # Panics
    ///
    /// Panics if removing the project panics.
    pub async fn remove_project(&self, project: ProjectName) -> Result<(), Error> {
        let this = self.clone();
        spawn_blocking(move || this.remove_project_now(&project))
            .await
            .expect("removing a project does not panic")
    }

    fn remove_project_now(&self, project: &ProjectName) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Held to the end, so that no task is created meanwhile.
        let running = self.running();
        running.as_ref().ok_or_else(Error::daemon_stopping)?;
        let tasks: Vec<_> = if self.0.nook.database(project).exists() {
            self.open_store(project)?
                .tasks()?
                .into_iter()
                .filter(|task| !task.state.is_finished())
                .map(|task| (task.id, task.state))
                .collect()
        } else {
            Vec::new()
        };
        // A push goes on in a task that has ended, and after the project is gone
        // it would have nothing to record its pull request in.
        let mut pushing: Vec<_> = running
            .iter()
            .flat_map(|running| &running.pushing)
            .filter(|(name, _)| name == project)
            .map(|(_, id)| *id)
            .collect();
        pushing.sort_unstable();
        if !tasks.is_empty() || !pushing.is_empty() {
            let busy: Vec<_> = tasks
                .iter()
                .map(|(id, state)| format!("task {id} is {state}"))
                .chain(
                    pushing
                        .iter()
                        .map(|id| format!("task {id} is being pushed")),
                )
                .collect();
            return Err(Error::other(format!(
                "the project was not removed, because {}; wait until every task has ended and \
                 every push is done, stop an active task with `nook task stop <task-id>`, or \
                 cancel a queued one with `nook task drop <task-id>`",
                busy.join(", ")
            )));
        }
        project::unregister(&self.0.nook, project)?;
        Ok(())
    }
}
