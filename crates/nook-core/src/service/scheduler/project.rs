//! Removing a project.

use std::sync::Arc;

use super::Scheduler;
use crate::Error;
use crate::repository::project::group::GroupName;
use crate::repository::project::{self, ProjectName, Registry};
use crate::run::lead::Seat;
use crate::system::error::describe;

impl Scheduler {
    /// Removes `project` from nook, as [`project::unregister`] does, unless one
    /// of its tasks is waiting, queued, or active, or is being pushed, or its gates are being
    /// tried, or its lead works. The conversation with a lead that waits for the person ends. Returns
    /// the name of the group if that is gone too.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project, if a task has not
    /// ended or is being pushed, while a trial runs or the lead works, and if the event store
    /// cannot be read or the registry not be written.
    pub async fn remove_project(&self, project: ProjectName) -> Result<Option<GroupName>, Error> {
        let seat = self.seat_of(&project).await?;
        self.lead_goes_on(async move |this| {
            let _alone = seat.alone().await;
            let (name, of_seat) = (project.clone(), Arc::clone(&seat));
            let group = this.blocking(move |this| this.remove_project_now(&name, &of_seat));
            let group = group.await?;
            // The project is gone, and a lead that cannot be stopped keeps nothing of it.
            if let Err(error) = this.end_lead(&project, &seat).await {
                let error = describe(&error);
                tracing::warn!(%project, error, "something of a lead is left");
            }
            Ok(group)
        })
        .await
    }

    fn remove_project_now(
        &self,
        project: &ProjectName,
        seat: &Seat,
    ) -> Result<Option<GroupName>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Held to the end, so that no task is created meanwhile.
        let running = self.running();
        let trying = &running.as_ref().ok_or_else(Error::daemon_stopping)?.trying;
        if trying.contains(project) {
            return Err(Error::other(
                "the project was not removed, because its gates are being tried; try again when \
                 that is over",
            ));
        }
        let tasks: Vec<_> = { self.open_store(project)?.tasks()?.into_iter() }
            .filter(|task| !task.state.is_finished())
            .map(|task| (task.id, task.state))
            .collect();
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
                 cancel one that has not started with `nook task drop <task-id>`",
                busy.join(", ")
            )));
        }
        if seat.works() {
            return Err(Error::other(
                "the project was not removed, because, as far as Nook can tell, its lead does \
                 something; go to it with `nook lead`, or end its conversation with \
                 `nook lead clear`",
            ));
        }
        let (_, group) = project::unregister(&self.0.nook, project)?;
        self.projects_changed();
        Ok(group)
    }
}
