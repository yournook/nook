//! Changing a task that waits to start, and saying why the next one does not start yet.

use std::collections::BTreeMap;

use super::{Running, Scheduler};
use crate::Error;
use crate::config::load_project;
use crate::dependency;
use crate::hold::{self, Limits};
use crate::next_start::StartReason;
use crate::project::{ProjectName, Registry};
use crate::pull_request::ClosedInQueue;
use crate::queue::{Next, Reschedule};
use crate::status::TaskReport;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};

impl Scheduler {
    /// Changes the priority of a task that waits to start, what it waits for, or its agent, and
    /// starts what may start then. Returns the task as it is after that. A task that runs goes
    /// on, whatever the others are now.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if the settings have no agent with the new name, if
    /// the task is a conversation that this agent cannot have, if this agent cannot read what the
    /// task is to read, if it was resumed in one of another agent, and as
    /// [`EventStore::reschedule`] does.
    pub async fn change_task(
        &self,
        project: ProjectName,
        id: TaskId,
        change: Reschedule,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            if let Some(name) = &change.agent {
                let history = store.history(id)?;
                this.ensure_can_have(&project, &store.task(id)?, &history, name)?;
                if let Some(conversation) = history.goes_on_in()
                    && conversation.agent != *name
                {
                    let instead = if store.holds_retry(id)? {
                        format!("`nook task retry {id} --agent {name}` begins a new one")
                    } else {
                        "drop it, and then retry it with another agent".to_owned()
                    };
                    return Err(Error::other(format!(
                        "task {id} was resumed in a conversation of the agent {}, which no other \
                         agent knows; {instead}",
                        conversation.agent
                    )));
                }
            }
            let task = {
                // Not while somebody takes the run over, who was told which agent it has.
                let _running = this.running();
                store.reschedule(id, &change)?
            };
            this.start_queued_of_now(&project);
            // The change is recorded, so the request did not fail.
            Ok(store.task(id).unwrap_or(task))
        })
        .await
    }

    /// Fails unless the run for which `task` waits, whose history that is, can have the agent
    /// `name`. Whether it knows the conversation in which the run is to go on is not looked at.
    pub(super) fn ensure_can_have(
        &self,
        project: &ProjectName,
        task: &Task,
        history: &History,
        name: &str,
    ) -> Result<(), Error> {
        let (_, loaded) = load_project(&self.0.nook, project)?;
        let agent = loaded.config.agent(Some(name))?;
        task.check_reach(project, agent)?;
        if history.talks() {
            agent.check_interactive(history.prompt().is_some())
        } else {
            history.ensure_told_alone(agent)
        }
    }

    /// The one of `tasks`, which are those of `project`, that starts [next](Next), and why it
    /// has not started yet.
    ///
    /// # Errors
    ///
    /// Fails if the event store cannot be read.
    pub(crate) async fn next_of(
        &self,
        project: &ProjectName,
        tasks: &[TaskReport],
    ) -> Result<Option<Next>, Error> {
        let name = project.clone();
        let closed = self.blocking(move |this| this.closed_in_queue(&name));
        let closed = closed.await?;
        let retry_stop = self.with_store(project, EventStore::retry_stop).await?;
        let in_order = |task: &TaskReport| {
            let turn = task.turn.as_ref()?;
            let is_held = closed.get(&task.id).is_some_and(|(_, is_held)| *is_held)
                || (retry_stop.is_some() && task.starts.queued_by == Some(StartReason::AutoRetry));
            let lets_others_go_first = !turn.same_files.is_empty() || is_held;
            Some((lets_others_go_first, turn.place?))
        };
        let next = { tasks.iter() }.filter_map(|task| Some((in_order(task)?, task)));
        let Some((_, next)) = next.min_by_key(|(order, _)| *order) else {
            return Ok(None);
        };
        let task = next.id;
        let waits = if next.state == TaskState::Waiting {
            Some(dependency::describe(&next.held_back_by, &next.blocked_by))
        } else {
            self.why_queued(project, task).await?
        };
        let reason = match closed.get(&task) {
            Some((closed, _)) => hold::and_closed(waits.as_deref(), *closed),
            None => waits.unwrap_or_else(|| "a slot is free, so it starts in a moment".to_owned()),
        };
        Ok(Some(Next { task, reason }))
    }

    /// Why the queued task `id` of `project` does not start, besides its closed pull request, or
    /// `None` if nothing keeps it.
    async fn why_queued(&self, project: &ProjectName, id: TaskId) -> Result<Option<String>, Error> {
        let name = project.clone();
        let read = self.blocking(move |this| this.limits_now(&name));
        let Some(limits) = read.await else {
            return Ok(Some(
                "the settings of the project cannot be read".to_owned(),
            ));
        };
        let is_paused = {
            let running = self.running();
            { running.as_ref() }.is_some_and(|running| running.closing.contains(project))
        };
        let hold = self.with_store(project, move |store| store.hold(&limits, id));
        Ok(match hold.await? {
            Some(hold) => Some(hold.to_string()),
            None => is_paused.then(|| "a task is being cleaned or dropped".to_owned()),
        })
    }

    /// What holds back the tasks of `project` now, or `None` if its settings cannot be read. It
    /// must be called where it may block.
    fn limits_now(&self, project: &ProjectName) -> Option<Limits> {
        let (registered, loaded) = load_project(&self.0.nook, project).ok()?;
        let short = self.measure(&registered, &loaded.config);
        let (running, closed) = (self.running(), Running::default());
        let running = running.as_ref().unwrap_or(&closed);
        Some(self.limits_of_queue(running, project, &loaded.config, &short))
    }

    /// What its closed pull request means for the start of each task of `project` that Nook lets
    /// wait, and whether that [holds it back](Task::held_by_rule) now. It must be called where it
    /// may block.
    fn closed_in_queue(
        &self,
        project: &ProjectName,
    ) -> Result<BTreeMap<TaskId, (ClosedInQueue, bool)>, Error> {
        let no_rule = self.without_a_rule(project);
        let tasks = self.open_store(project)?.tasks()?;
        let closed = { tasks.iter() }.filter_map(|task| {
            let closed = task.closed_in_queue()?;
            Some((task.id, (closed, task.held_by_rule(&no_rule))))
        });
        Ok(closed.collect())
    }

    /// Says on each of `tasks` of `project` whether the stop of the automatic retries holds it back,
    /// and corrects the recorded reason of each whose pull request was closed
    /// while Nook lets it wait, or that names something that the machine lacked when the task was
    /// queued: it says why the task waits now. So whoever is told of the task never hears of a lack
    /// that is over. A rule can drop the task until it starts, so its reason says that also after
    /// GitHub has answered that none does. It must be called where it may block, and measures
    /// nothing if there is no such reason.
    pub(crate) fn tell_why_now<'a>(
        &self,
        project: &ProjectName,
        tasks: impl IntoIterator<Item = &'a mut TaskReport>,
    ) {
        let mut tasks: Vec<_> = tasks.into_iter().collect();
        self.tell_retry_stop(project, &mut tasks);
        tasks.retain(|task| task.state.is_pending());
        if tasks.is_empty() {
            return;
        }
        // Without the store, the recorded reason is all that is known.
        let closed = self.closed_in_queue(project).unwrap_or_default();
        let closed = |task: &TaskReport| closed.get(&task.id).map(|(closed, _)| *closed);
        tasks.retain_mut(|task| match closed(task) {
            Some(closed) => {
                if closed == ClosedInQueue::Refused {
                    // To allow the retries would not start it.
                    task.starts.retry_stop = None;
                }
                task.reason = hold::as_reason(None, closed);
                // What a waiting task waits for is in fields of its own.
                closed == ClosedInQueue::Held && task.state == TaskState::Queued
            }
            None => hold::lacks(&task.reason).is_some(),
        });
        if tasks.is_empty() {
            return;
        }
        let now = self.open_store(project).ok().zip(self.limits_now(project));
        for task in tasks {
            let hold = now.as_ref().and_then(|(store, limits)| {
                let hold = store.hold(limits, task.id).ok()??;
                Some((hold, limits))
            });
            match (closed(task), hold) {
                (Some(closed), Some((hold, _))) => {
                    task.reason = hold::as_reason(Some(&hold), closed);
                }
                (Some(_), None) => {}
                (None, Some((hold, limits))) => {
                    task.reason = hold::now(&task.reason, &hold.why(limits));
                }
                (None, None) => task.reason = hold::without_lack(&task.reason),
            }
        }
    }
}

#[cfg(test)]
mod tests;
