//! Running the checks of a task again that an earlier daemon left Verifying.
//!
//! [`recover_within`](crate::recovery::recover_within) decides that, and has recorded it. The task
//! has had its slot all along, so nothing holds it back now.

use super::Scheduler;
use crate::Error;
use crate::config::load_project;
use crate::error::describe;
use crate::project::ProjectName;
use crate::task::TaskId;

impl Scheduler {
    /// Runs the checks of these `tasks`, which are Verifying although nothing runs them. One whose
    /// checks cannot start becomes an Error.
    ///
    /// Has to come before anything else starts, so that they keep their slots.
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
                    this.end_unchecked(project, id, describe(&error));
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

    /// Records that the checks of the task did not start because of `reason`. That can take until
    /// the store works again, and the daemon serves its clients meanwhile.
    fn end_unchecked(&self, project: ProjectName, id: TaskId, reason: String) {
        let this = self.clone();
        let end = async move {
            let of = project.clone();
            let recorded = this.until_store_works(
                id,
                "could not record that the checks did not start",
                move |this| this.record_error(&of, id, reason.clone(), false),
            );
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
