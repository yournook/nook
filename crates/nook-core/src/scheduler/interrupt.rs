//! Interrupting and stopping a task.

use tokio::task::spawn_blocking;

use super::{Scheduler, SchedulerError};
use crate::Error;
use crate::event::{StateChanged, current_run};
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
#[cfg(doc)]
use crate::store::EventStore;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

impl Scheduler {
    /// Interrupts a task and returns without waiting for its end. An active
    /// task stops what it runs and ends in Error. A queued one is cancelled,
    /// so it ends in Cleaned without having started, unless it is queued for a
    /// retry: that one has a worktree, which [`clean`](Self::clean) removes. One
    /// that has ended is left as it is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, [`SchedulerError::NotStoppable`] if the task is queued for a
    /// retry, and the errors of [`EventStore::change_state`].
    ///
    /// # Panics
    ///
    /// Panics if interrupting the task panics.
    pub async fn interrupt(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        let this = self.clone();
        spawn_blocking(move || this.interrupt_now(project, id))
            .await
            .expect("interrupting a task does not panic")
    }

    fn interrupt_now(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        let task = store.task(id)?;
        if let Some(controls) = running.controls.get(&(project, id)) {
            controls.interrupt.send_replace(true);
        } else if task.state == TaskState::Queued {
            if current_run(&store.events(id)?) > 1 {
                return Err(SchedulerError::NotStoppable {
                    id,
                    state: task.state,
                }
                .into());
            }
            let change = StateChanged::new(
                task.state,
                Trigger::Cancel,
                "cancelled by the user while queued".to_owned(),
            )?;
            store.change_state(id, change)?;
            self.0.ended.send_replace(());
        }
        Ok(())
    }

    /// Stops an active task: stops the process group of the step that runs,
    /// waits until the task has ended, and returns it. It is then in Error,
    /// unless it ended in another way before the step could be stopped.
    ///
    /// # Errors
    ///
    /// Returns [`SchedulerError::NotStoppable`] if the task is queued or has ended,
    /// [`Error::DaemonStopping`] once the scheduler is closed, and the errors
    /// of [`Scheduler::wait`].
    ///
    /// # Panics
    ///
    /// Panics if stopping the task panics.
    pub async fn stop(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let (this, name) = (self.clone(), project.clone());
        spawn_blocking(move || this.interrupt_active(name, id))
            .await
            .expect("stopping a task does not panic")?;
        self.wait(project, id).await
    }

    pub(super) fn interrupt_active(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        let state = store.task(id)?.state;
        match running.controls.get(&(project, id)) {
            // A task that has just ended can still have its controls.
            Some(controls) if !state.is_finished() => {
                controls.interrupt.send_replace(true);
                Ok(())
            }
            _ => Err(SchedulerError::NotStoppable { id, state }.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::Duration;

    use nook_test_support::{FakeAgent, Step, TempHome, TestRepo};
    use tokio::time::timeout;

    use crate::Error;
    use crate::lock::ProjectLock;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::scheduler::{Scheduler, SchedulerError};
    use crate::store::EventStore;
    use crate::supervisor::Supervisor;
    use crate::task::TaskState;

    /// A run records the Error of its agent before it compares the refs, which needs the
    /// lock of the project. So the lock holds the run where the task has ended and its
    /// controls are still there.
    #[tokio::test]
    async fn a_task_that_has_just_ended_is_not_stopped_while_its_controls_are_there() {
        let home = TempHome::new();
        let gate = home.path().join("gate");
        let agent = FakeAgent::new()
            .step(Step::WaitForFile(gate.clone()))
            .exit(1)
            .write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let store = EventStore::open(&nook, &project).unwrap();
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
        let mut recorded = scheduler.0.recorded.subscribe();
        let mut reach = async |id, state| {
            let reached = async {
                while store.task(id).unwrap().state != state {
                    recorded.changed().await.unwrap();
                }
            };
            let in_time = timeout(Duration::from_secs(60), reached).await.is_ok();
            assert!(in_time, "not {state}: {:?}", store.task(id).unwrap());
        };
        let prompt = "a prompt".to_owned();
        let request = scheduler.request(project.clone(), None, None, Vec::new(), prompt);
        let id = request.await.unwrap().id;
        // The refs to compare with are read by then, so the lock is free.
        reach(id, TaskState::Running).await;
        let lock = ProjectLock::acquire(&nook.project_lock(&project)).unwrap();
        fs::write(gate, "").unwrap();
        reach(id, TaskState::Error).await;
        let events = store.events(id).unwrap();

        let stopped = scheduler.stop(&project, id).await;

        let is_refused = matches!(
            &stopped,
            Err(Error::Scheduler(SchedulerError::NotStoppable { id: refused, state: TaskState::Error })) if *refused == id
        );
        assert!(is_refused, "{stopped:?}");
        let key = (project.clone(), id);
        let interrupted = scheduler.running().as_ref().and_then(|running| {
            let controls = running.controls.get(&key)?;
            Some(*controls.interrupt.borrow())
        });
        assert_eq!(interrupted, Some(false), "None if the controls are gone");

        let mut ended = scheduler.0.ended.subscribe();
        drop(lock);
        ended.changed().await.unwrap();
        assert_eq!(store.events(id).unwrap(), events);
    }
}
