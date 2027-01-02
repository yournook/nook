use std::sync::Arc;

use nook_protocol::lead::LeadOf;

use super::Scheduler;
use crate::Error;
use crate::repository::project::group::{GroupName, MayGo, ProjectGroup};
use crate::repository::project::{self, ProjectName, Registry};
use crate::run::lead::Seat;
use crate::run::shell::{Unused, end_all};
use crate::system::error::describe;

impl Scheduler {
    /// Refused while one of its tasks is waiting, queued, active, or being pushed, somebody uses a
    /// terminal of it, or its lead works, or the lead of its group if that is gone too. The
    /// conversation with a lead that waits for the person ends. Returns the name of the group if that
    /// is gone too.
    pub async fn remove_project(&self, project: ProjectName) -> Result<Option<GroupName>, Error> {
        let of = LeadOf::Project(project.clone());
        let seat = self.seat_of(&of).await?;
        self.lead_goes_on(async move |this| {
            let _alone = seat.alone().await;
            let (name, of_seat) = (project.clone(), Arc::clone(&seat));
            let gone = this.blocking(move |this| {
                let terminals = this.hold_terminals(&name)?;
                let mut held = Vec::new();
                let may_go = &mut |group: &ProjectGroup| this.hold_lead(group, &mut held);
                let group = this.remove_project_now(&name, &of_seat, may_go)?;
                Ok::<_, Error>((group, held, terminals))
            });
            let (group, held, terminals) = gone.await?;
            end_all(terminals.iter().filter_map(|unused| unused.shell.as_ref())).await;
            this.end_held(held).await;
            // A lead that cannot be stopped keeps nothing of the project.
            if let Err(error) = this.end_lead(&of, &seat).await {
                let error = describe(&error);
                tracing::warn!(%project, error, "something of a lead is left");
            }
            Ok(group)
        })
        .await
    }

    /// Nobody can open one in the project anymore then, also not for a task that had none.
    pub(super) fn hold_terminals(&self, project: &ProjectName) -> Result<Vec<Unused>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let tasks = self.open_store(project)?.tasks()?;
        let tasks = tasks.iter().map(|task| task.id);
        self.0.terminals.hold_project(project, tasks, self.1)
    }

    fn remove_project_now(
        &self,
        project: &ProjectName,
        seat: &Seat,
        may_go: MayGo<'_>,
    ) -> Result<Option<GroupName>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Held to the end, so that no task is created meanwhile.
        let running = self.running();
        if running.is_none() {
            return Err(Error::daemon_stopping());
        }
        let tasks: Vec<_> = { self.open_store(project)?.tasks()?.into_iter() }
            .filter(|task| !task.state.is_finished())
            .map(|task| (task.id, task.state))
            .collect();
        // A push goes on in a task that has ended, and would have nothing to record its pull
        // request in.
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
                "the project was not removed, because, as far as nook can tell, its lead does \
                 something; go to it with `nook lead`, or end its conversation with \
                 `nook lead clear`",
            ));
        }
        let (_, group) = project::unregister(&self.0.nook, project, may_go)?;
        self.projects_changed();
        Ok(group)
    }
}
