//! Changing a task that waits to start, and saying why the next one does not start yet.

use super::Scheduler;
use crate::Error;
use crate::dependency;
use crate::project::{ProjectName, Registry};
use crate::queue::{Next, Reschedule};
use crate::status::TaskReport;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};

impl Scheduler {
    /// Changes the priority of a task that waits to start, or what it waits for, and starts
    /// what may start then. Returns the task as it is after that. A task that runs goes on,
    /// whatever the others are now.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and as [`EventStore::reschedule`] does.
    pub async fn change_task(
        &self,
        project: ProjectName,
        id: TaskId,
        change: Reschedule,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            let task = store.reschedule(id, &change)?;
            this.start_queued_of_now(&project);
            // The change is recorded, so the request did not fail.
            Ok(store.task(id).unwrap_or(task))
        })
        .await
    }

    /// The first of `tasks`, which are those of `project`, in the order in which they start,
    /// and why it has not started yet.
    ///
    /// # Errors
    ///
    /// Fails if the event store cannot be read.
    pub(crate) async fn next_of(
        &self,
        project: &ProjectName,
        tasks: &[TaskReport],
    ) -> Result<Option<Next>, Error> {
        let is_first = |task: &&TaskReport| {
            let place = task.turn.as_ref().and_then(|turn| turn.place);
            place == Some(1)
        };
        let Some(first) = tasks.iter().find(is_first) else {
            return Ok(None);
        };
        let reason = if first.state == TaskState::Waiting {
            dependency::describe(&first.held_back_by)
        } else {
            self.why_queued(project).await?
        };
        let task = first.id;
        Ok(Some(Next { task, reason }))
    }

    /// Why the queued tasks of `project` do not start.
    async fn why_queued(&self, project: &ProjectName) -> Result<String, Error> {
        let Some(limit) = self.max_parallel(project).await else {
            return Ok("the settings of the project cannot be read".to_owned());
        };
        let limit = u32::try_from(limit.get()).unwrap_or(u32::MAX);
        let used = self.with_store(project, EventStore::used_slots).await?;
        let running = self.running();
        let is_paused = { running.as_ref() }.is_some_and(|it| it.closing.contains(project));
        Ok(match limit {
            1 if used >= 1 => "the only slot is in use".to_owned(),
            _ if used >= limit => format!("all {limit} slots are in use"),
            _ if is_paused => "a task is being cleaned or dropped".to_owned(),
            _ => "a slot is free, so it starts in a moment".to_owned(),
        })
    }
}
