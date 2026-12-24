//! Changing a task that waits to start, and saying why the next one does not start yet.

use super::{Running, Scheduler};
use crate::Error;
use crate::config::load_project;
use crate::dependency;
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
    /// the task is a conversation that this agent cannot have, and as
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
                if history.talks() {
                    agent.check_interactive(history.prompt().is_some())?;
                }
            }
            let task = store.reschedule(id, &change)?;
            this.start_queued_of_now(&project);
            // The change is recorded, so the request did not fail.
            Ok(store.task(id).unwrap_or(task))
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
        let in_order = |task: &TaskReport| {
            let turn = task.turn.as_ref()?;
            Some((!turn.same_files.is_empty(), turn.place?))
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
        let Some(config) = self.config_of(project).await else {
            return Ok("the settings of the project cannot be read".to_owned());
        };
        let (limits, is_paused) = {
            let (running, closed) = (self.running(), Running::default());
            let running = running.as_ref().unwrap_or(&closed);
            (running.limits(&config), running.closing.contains(project))
        };
        let hold = self.with_store(project, move |store| store.hold(&limits, id));
        Ok(match hold.await? {
            Some(hold) => hold.to_string(),
            None if is_paused => "a task is being cleaned or dropped".to_owned(),
            None => "a slot is free, so it starts in a moment".to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nook_test_support::{TempHome, TestRepo};

    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::queue::Priority::{self, Normal, Urgent};
    use crate::scheduler::{NewTask, QueuePause, Scheduler, Work};
    use crate::store::EventStore;
    use crate::store::fixture::{change, created};
    use crate::supervisor::Supervisor;
    use crate::task::{TaskId, TaskState};

    /// The project `app`. Its active tasks are only recorded, so nothing runs and no slot
    /// gets free by itself.
    struct Fixture {
        project: ProjectName,
        store: EventStore,
        scheduler: Scheduler,
        _home: TempHome,
    }

    impl Fixture {
        /// All of the `slots` are in use, by the tasks from 1 on.
        fn new(slots: u64) -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write_nook_toml(&format!(
                "max_parallel = {slots}\n\
                 [[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{{prompt}}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
            ));
            repo.commit("initial commit");
            home.register_project("app", repo.path());
            let nook = NookDir::new(home.nook_dir());
            let project: ProjectName = "app".parse().unwrap();
            let mut store = EventStore::open(&nook, &project).unwrap();
            for _ in 0..slots {
                let active = |id| created(&format!("nook/{id}"));
                store.create_task(active).unwrap();
            }
            let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
            Self {
                project,
                store,
                scheduler: Scheduler::new(nook, Arc::new(Supervisor::new()), environment),
                _home: home,
            }
        }

        /// Asks for a task that needs the tasks in `after`.
        async fn request(&self, priority: Priority, after: &[TaskId]) {
            let work = Work::Prompt("a prompt".to_owned());
            let new = NewTask {
                priority,
                after: after.to_vec(),
                ..NewTask::new(self.project.clone(), work)
            };
            self.scheduler.request(new).await.unwrap();
        }

        /// Ends task 1, without the scheduler, which would start the next one.
        fn free_a_slot(&mut self) {
            let failed = change(TaskState::Preparing, TaskState::Failed, "test");
            self.store.change_state(first(), failed).unwrap();
        }

        /// The task that starts next, and why it has not started yet.
        async fn next(&self) -> Option<String> {
            let tasks = self.scheduler.tasks(&self.project).await.unwrap();
            let next = self.scheduler.next_of(&self.project, &tasks).await;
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
            let mut fixture = Fixture::new(slots);
            fixture.request(Normal, &[]).await;
            let told = |reason| Some(format!("task {}: {reason}", slots + 1));
            assert_eq!(fixture.next().await, told(in_use));

            fixture.free_a_slot();
            let soon = "a slot is free, so it starts in a moment";
            assert_eq!(fixture.next().await, told(soon));

            let _pause = QueuePause::new(&fixture.scheduler, &fixture.project);
            let paused = "a task is being cleaned or dropped";
            assert_eq!(fixture.next().await, told(paused));
        }
    }
}
