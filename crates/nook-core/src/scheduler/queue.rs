//! Changing a task that waits to start, and saying why the next one does not start yet.

use std::collections::BTreeMap;

use super::{Running, Scheduler};
use crate::Error;
use crate::config::load_project;
use crate::dependency;
use crate::hold::{self, Hold, Limits};
use crate::project::{ProjectName, Registry};
use crate::queue::{Next, Reschedule};
use crate::status::TaskReport;
#[cfg(doc)]
use crate::store::EventStore;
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
                let (_, loaded) = load_project(&this.0.nook, &project)?;
                let agent = loaded.config.agent(Some(name))?;
                let history = store.history(id)?;
                if let Some(conversation) = history.goes_on_in()
                    && conversation.agent != *name
                {
                    return Err(Error::other(format!(
                        "task {id} was resumed in a conversation of the agent {}, which no other \
                         agent knows; drop it, and then retry it with another agent",
                        conversation.agent
                    )));
                }
                store.task(id)?.check_reach(&project, agent)?;
                if history.talks() {
                    agent.check_interactive(history.prompt().is_some())?;
                }
            }
            let task = store.reschedule(id, &change)?;
            this.start_queued_of_now(&project);
            // The change is recorded, so the request did not fail.
            let mut task = store.task(id).unwrap_or(task);
            this.tell_why_now(&project, [(id, task.state, &mut task.reason)]);
            Ok(task)
        })
        .await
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
        let held = self.blocking(move |this| this.held_by_rules(&name)).await?;
        let in_order = |task: &TaskReport| {
            let turn = task.turn.as_ref()?;
            let lets_others_go_first = !turn.same_files.is_empty() || held.contains_key(&task.id);
            Some((lets_others_go_first, turn.place?))
        };
        let next = { tasks.iter() }.filter_map(|task| Some((in_order(task)?, task)));
        let Some((_, next)) = next.min_by_key(|(order, _)| *order) else {
            return Ok(None);
        };
        let task = next.id;
        let reason = if next.state == TaskState::Waiting {
            dependency::describe(&next.held_back_by, &next.blocked_by)
        } else {
            self.why_queued(project, task).await?
        };
        Ok(Some(Next { task, reason }))
    }

    /// Why the queued task `id` of `project` does not start.
    async fn why_queued(&self, project: &ProjectName, id: TaskId) -> Result<String, Error> {
        let name = project.clone();
        let read = self.blocking(move |this| this.limits_now(&name));
        let Some(limits) = read.await else {
            return Ok("the settings of the project cannot be read".to_owned());
        };
        let is_paused = {
            let running = self.running();
            { running.as_ref() }.is_some_and(|running| running.closing.contains(project))
        };
        let hold = self.with_store(project, move |store| store.hold(&limits, id));
        Ok(match hold.await? {
            Some(hold) => hold.to_string(),
            None if is_paused => "a task is being cleaned or dropped".to_owned(),
            None => "a slot is free, so it starts in a moment".to_owned(),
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

    /// The queued tasks of `project` that a rule about their closed pull request
    /// [holds back](Task::held_by_rule), each with that. It must be called where it may block.
    fn held_by_rules(&self, project: &ProjectName) -> Result<BTreeMap<TaskId, Hold>, Error> {
        let no_rule = self.without_a_rule(project);
        let tasks = self.open_store(project)?.tasks()?;
        let queued = { tasks.iter() }.filter(|task| task.state == TaskState::Queued);
        let held = queued.filter_map(|task| Some((task.id, task.held_by_rule(&no_rule)?)));
        Ok(held.collect())
    }

    /// Corrects the recorded reason of each of `tasks` of `project` that a rule holds back now, or
    /// that names something that the machine lacked when the task was queued: it says what holds the
    /// task back now. So whoever is told of the task never hears of a lack that is over. It must be
    /// called where it may block, and measures nothing if there is no such reason.
    pub(super) fn tell_why_now<'a>(
        &self,
        project: &ProjectName,
        tasks: impl IntoIterator<Item = (TaskId, TaskState, &'a mut String)>,
    ) {
        let queued = { tasks.into_iter() }.filter(|(_, state, _)| *state == TaskState::Queued);
        let mut tasks: Vec<_> = queued.collect();
        if tasks.is_empty() {
            return;
        }
        // Without the store, the recorded reason is all that is known.
        let by_rules = self.held_by_rules(project).unwrap_or_default();
        tasks.retain_mut(|(id, _, reason)| {
            if let Some(hold) = by_rules.get(id) {
                **reason = format!("waiting because {hold}");
                return false;
            }
            hold::lacks(reason).is_some()
        });
        if tasks.is_empty() {
            return;
        }
        let now = self.open_store(project).ok().zip(self.limits_now(project));
        for (id, _, reason) in tasks {
            let hold = now.as_ref().and_then(|(store, limits)| {
                let hold = store.hold(limits, id).ok()??;
                Some(hold.why(limits))
            });
            *reason = match hold {
                Some(why) => hold::now(reason, &why),
                None => hold::without_lack(reason),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::queue::Priority::{self, Normal, Urgent};
    use crate::scheduler::fixture::{App, DO_NOTHING};
    use crate::scheduler::{NewTask, QueuePause};
    use crate::store::fixture::{change, created};
    use crate::task::{TaskId, TaskState};

    /// The active tasks of the project are only recorded, so nothing runs and no slot gets
    /// free by itself.
    struct Fixture {
        app: App,
    }

    impl Fixture {
        /// All of the `slots` are in use, by the tasks from 1 on.
        fn new(slots: u64) -> Self {
            let app = App::new(&format!("max_parallel = {slots}\n{DO_NOTHING}"));
            let mut store = app.open_store();
            for _ in 0..slots {
                let active = |id| created(&format!("nook/{id}"));
                store.create_task(active).unwrap();
            }
            Self { app }
        }

        /// Asks for a task that needs the tasks in `after`.
        async fn request(&self, priority: Priority, after: &[TaskId]) {
            let new = NewTask {
                priority,
                after: after.to_vec(),
                ..self.app.new_task()
            };
            self.app.scheduler.request(new).await.unwrap();
        }

        /// Ends task 1, without the scheduler, which would start the next one.
        fn free_a_slot(&self) {
            let failed = change(TaskState::Preparing, TaskState::Failed, "test");
            let mut store = self.app.open_store();
            store.change_state(first(), failed).unwrap();
        }

        /// The task that starts next, and why it has not started yet.
        async fn next(&self) -> Option<String> {
            let App {
                scheduler, project, ..
            } = &self.app;
            let tasks = scheduler.tasks(project).await.unwrap();
            let next = scheduler.next_of(project, &tasks).await;
            let next = next.unwrap()?;
            Some(format!("task {}: {}", next.task, next.reason))
        }
    }

    fn first() -> TaskId {
        TaskId::new(1).unwrap()
    }

    #[tokio::test]
    async fn the_next_task_is_the_urgent_one_and_says_which_task_it_waits_for() {
        let fixture = Fixture::new(1);
        assert_eq!(fixture.next().await, None);

        fixture.request(Normal, &[]).await;
        let queued = "task 2: the only slot is in use";
        assert_eq!(fixture.next().await.as_deref(), Some(queued));

        fixture.request(Urgent, &[first()]).await;
        let waits = "task 3: waits for task 1 (preparing)";
        assert_eq!(fixture.next().await.as_deref(), Some(waits));
    }

    #[tokio::test]
    async fn a_queued_task_says_why_it_does_not_start() {
        for (slots, in_use) in [
            (1, "the only slot is in use"),
            (2, "all 2 slots are in use"),
        ] {
            let fixture = Fixture::new(slots);
            fixture.request(Normal, &[]).await;
            let told = |reason| Some(format!("task {}: {reason}", slots + 1));
            assert_eq!(fixture.next().await, told(in_use));

            fixture.free_a_slot();
            let soon = "a slot is free, so it starts in a moment";
            assert_eq!(fixture.next().await, told(soon));

            let _pause = QueuePause::new(&fixture.app.scheduler, &fixture.app.project);
            let paused = "a task is being cleaned or dropped";
            assert_eq!(fixture.next().await, told(paused));
        }
    }
}
