//! Removing a project.

use super::Scheduler;
use crate::Error;
use crate::lead::program::Program;
use crate::project::group::GroupName;
use crate::project::{self, ProjectName, Registry};

/// What a person is told if the project stays after all, because the registry cannot be written.
const END_OF_LEAD: &str = "Nook ended the program of the lead, because its project was to be \
                           removed.";

impl Scheduler {
    /// Removes `project` from nook, as [`project::unregister`] does, unless one
    /// of its tasks is waiting, queued, or active, or is being pushed, or its gates are being
    /// tried, or its lead works. A lead that waits for the person ends, and its copy of the
    /// repository goes. The conversation with the lead of its group ends, also if that works. Returns
    /// the name of the group if that is gone too.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project, if a task has not
    /// ended or is being pushed, while a trial runs or the lead works, and if the event store or the
    /// record of the lead cannot be read or the registry not be written. Also fails if only what the
    /// lead has left could not be removed.
    pub async fn remove_project(&self, project: ProjectName) -> Result<Option<GroupName>, Error> {
        let name = project.clone();
        self.remove_with_lead(project, move |this, lead| {
            this.remove_project_now(&name, lead)
        })
        .await
    }

    fn remove_project_now(
        &self,
        project: &ProjectName,
        lead: Option<&Program>,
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
        // Last, because it ends the program.
        if lead.is_some_and(|lead| !lead.end(END_OF_LEAD)) {
            return Err(Error::other(
                "the project was not removed, because, as far as Nook can tell, its lead is in the \
                 middle of an answer; go to it with `nook lead`, or end its conversation with \
                 `nook lead clear`",
            ));
        }
        let before = Registry::load(&self.0.nook)?;
        let (_, group) = project::unregister(&self.0.nook, project)?;
        self.note_gone(&before);
        self.projects_changed();
        self.look_after_groups();
        Ok(group)
    }
}
