//! Running the checks of a task again that an earlier daemon left Verifying.

use super::Scheduler;
use crate::Error;
use crate::records::config::load_project;
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::system::error::describe;

impl Scheduler {
    /// Has to come before anything else starts, so that `tasks` keep their slots.
    pub(crate) async fn check_again(&self, tasks: Vec<(ProjectName, TaskId)>) {
        self.blocking(move |this| {
            for (project, id) in tasks {
                if let Err(error) = this.start_checks(&project, id) {
                    tracing::error!(
                        project = project.as_str(),
                        task = %id,
                        error = describe(&error),
                        "could not start the checks again"
                    );
                    this.end_unchecked(project, id, error);
                }
            }
        })
        .await;
    }

    fn start_checks(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let loaded = load_project(&self.0.nook, project)?;
        let task = self.open_store(project)?.task(id)?;
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        running.start(self, project, task, &loaded);
        Ok(())
    }

    /// The record can take until the store works again, and the daemon serves its clients
    /// meanwhile.
    fn end_unchecked(&self, project: ProjectName, id: TaskId, why: Error) {
        let this = self.clone();
        let end = async move {
            let failure = "could not record that the checks did not start";
            let recorded = this.end_with_error((&project, id), &why, failure);
            if let Err(error) = recorded.await {
                tracing::error!(
                    project = project.as_str(),
                    task = %id,
                    error = describe(&error),
                    "could not record that the checks did not start"
                );
            }
            this.blocking(move |this| this.after_closing(&project, false))
                .await;
        };
        if let Some(running) = self.running().as_mut() {
            running.tasks.spawn(end);
        }
    }
}
