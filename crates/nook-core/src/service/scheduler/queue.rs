use std::collections::BTreeSet;

use nook_protocol::dependency;

use super::{Running, Scheduler};
use crate::Error;
use crate::records::config::load_project;
use crate::records::hold::{self, Limits};
use crate::records::queue::{Next, Reschedule};
use crate::records::status::TaskReport;
use crate::records::task::history::History;
use crate::records::task::{Seen, Task, TaskId, TaskState};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Also starts what may start then. A task that runs goes on, whatever the others are now.
    pub async fn change_task(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        change: Reschedule,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            if let Some(name) = &change.agent {
                let history = store.history(id)?;
                this.ensure_can_have(&project, &history, name)?;
                if let Some(conversation) = history.goes_on_in()
                    && conversation.agent != *name
                {
                    return Err(Error::other(format!(
                        "task {id} was resumed in a conversation of the agent {}, which no other \
                         agent knows; drop it, and then retry it with another agent",
                        conversation.agent
                    )));
                }
            }
            let task = store.reschedule(seen, &change)?;
            this.start_queued_of_now(&project);
            // The change is recorded, so the request did not fail.
            Ok(store.task(id).unwrap_or(task))
        })
        .await
    }

    /// Does not look at whether the agent knows the conversation in which the run is to go on.
    pub(super) fn ensure_can_have(
        &self,
        project: &ProjectName,
        history: &History,
        name: &str,
    ) -> Result<(), Error> {
        let (_, loaded) = load_project(&self.0.nook, project)?;
        let agent = loaded.config.agent(Some(name))?;
        if history.talks() {
            agent.check_interactive(history.prompt().is_some())
        } else {
            history.ensure_told_alone(agent)
        }
    }

    /// The task that starts [next](Next), and why it has not started yet.
    pub(crate) async fn next_of(
        &self,
        project: &ProjectName,
        tasks: &[TaskReport],
    ) -> Result<Option<Next>, Error> {
        let in_order = |task: &TaskReport| {
            let turn = task.turn.as_ref()?;
            Some((turn.own_hold().is_some(), turn.place?))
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
        let reason = waits.unwrap_or_else(|| "a slot is free, so it starts in a moment".to_owned());
        Ok(Some(Next { task, reason }))
    }

    /// `None` if nothing keeps the task.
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

    /// `None` if the settings or the tasks cannot be read. It must be called where it may block.
    fn limits_now(&self, project: &ProjectName) -> Option<Limits> {
        let read = load_project(&self.0.nook, project).ok()?;
        let store = self.open_store(project).ok()?;
        let short = self.look_for_queue(&store, &read).ok()?;
        let (running, closed) = (self.running(), Running::default());
        let running = running.as_ref().unwrap_or(&closed);
        Some(running.limits(&read.1.config, &short))
    }

    /// Corrects the recorded reason of each task that [is left](Task::is_left_in_the_queue) because
    /// its pull request was closed, or that names a lack of the machine, so nobody is told of a
    /// lack that is over. It must be called where it may block, and measures nothing if there is no
    /// such reason. It also names the teardown that the last look found for a task.
    pub(crate) fn tell_why_now<'a>(
        &self,
        project: &ProjectName,
        tasks: impl IntoIterator<Item = &'a mut TaskReport>,
    ) {
        let tasks = tasks.into_iter();
        let mut tasks: Vec<_> = tasks.filter(|task| task.state.is_pending()).collect();
        if tasks.is_empty() {
            return;
        }
        let teardowns = self.0.held.borrow().by_teardown(project).to_vec();
        for task in &mut tasks {
            let left = teardowns.iter().find(|left| left.task == task.id);
            if let Some(turn) = &mut task.turn {
                turn.teardown_group = left.map(|left| left.group);
            }
        }
        // Without the store, the recorded reason is all that is known.
        let store = self.open_store(project).ok();
        let left = { store.iter() }
            .filter_map(|store| store.tasks().ok())
            .flatten();
        let left = left.filter(Task::is_left_in_the_queue).map(|task| task.id);
        let left: BTreeSet<_> = left.collect();
        for task in tasks.extract_if(.., |task| left.contains(&task.id)) {
            task.reason = hold::as_closed();
        }
        tasks.retain(|task| hold::lacks(&task.reason).is_some());
        if tasks.is_empty() {
            return;
        }
        let now = store.zip(self.limits_now(project));
        for task in tasks {
            let hold = now.as_ref().and_then(|(store, limits)| {
                let hold = store.hold(limits, task.id).ok()??;
                Some(hold.why(limits))
            });
            task.reason = match hold {
                Some(why) => hold::now(&task.reason, &why),
                None => hold::without_lack(&task.reason),
            };
        }
    }
}

#[cfg(test)]
mod tests;
