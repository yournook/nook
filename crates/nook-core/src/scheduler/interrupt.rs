//! Interrupting and stopping a task.

use super::Scheduler;
use crate::Error;
use crate::event::StateChanged;
use crate::project::{ProjectName, Registry};
use crate::recovery::kept::StopOf;
#[cfg(doc)]
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

impl Scheduler {
    /// Interrupts a task and returns without waiting for its end. An active
    /// task stops what it runs and ends in Error. A waiting or queued one is cancelled,
    /// so it ends in Cleaned without having started, unless it waits to run
    /// again: that one has a worktree, which [`clean`](Self::clean) removes. One
    /// that has ended is left as it is.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task waits to run again, and as [`EventStore::change_state`] does.
    pub async fn interrupt(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        self.blocking(move |this| this.interrupt_now(project, id))
            .await
    }

    fn interrupt_now(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        let task = store.task(id)?;
        if let Some(controls) = running.controls.get(&(project, id)) {
            // First, because the step can take a while to end, and the daemon can be killed then.
            store.keep_stop(StopOf::User, |of| of == id);
            controls.interrupt.send_replace(true);
        } else if task.state.is_pending() {
            if task.runs > 1 {
                return Err(not_stoppable(id, task.state));
            }
            let change = StateChanged::new(
                task.state,
                Trigger::Cancel,
                format!("cancelled by the user while {}", task.state),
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
    /// Fails if the task has not started or has ended, once the scheduler is closed, and as
    /// [`Scheduler::wait`] does.
    pub async fn stop(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let name = project.clone();
        self.blocking(move |this| this.interrupt_active(name, id))
            .await?;
        self.wait(project, id).await
    }

    pub(super) fn interrupt_active(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        let state = store.task(id)?.state;
        match running.controls.get(&(project, id)) {
            // A task that has just ended can still have its controls.
            Some(controls) if !state.is_finished() => {
                // First, as in `interrupt_now`.
                store.keep_stop(StopOf::User, |of| of == id);
                controls.interrupt.send_replace(true);
                Ok(())
            }
            _ => Err(not_stoppable(id, state)),
        }
    }
}

fn not_stoppable(id: TaskId, state: TaskState) -> Error {
    let why = if state.is_pending() {
        format!("it has not started, so cancel it with `nook task drop {id}`")
    } else {
        "only a preparing, running, or verifying task can be stopped".to_owned()
    };
    Error::other(format!("task {id} is {state}; {why}"))
}

#[cfg(test)]
mod tests {
    use tokio::sync::watch;
    use tokio::task::spawn_blocking;

    use crate::changes;
    use crate::scheduler::Controls;
    use crate::scheduler::fixture::{App, DO_NOTHING};
    use crate::terminal;

    /// The controls of a run are removed a moment after its end is recorded. Here they are put
    /// back, which stands for that moment.
    #[tokio::test]
    async fn a_task_that_has_just_ended_is_not_stopped_while_its_controls_are_there() {
        let app = App::new(&DO_NOTHING.replacen("\"true\"", "\"false\"", 1));
        let (scheduler, project) = (&app.scheduler, &app.project);
        let store = app.open_store();
        let id = app.request().await;
        scheduler.wait(project, id).await.unwrap();
        let (waits, name) = (scheduler.clone(), project.clone());
        let over = spawn_blocking(move || waits.wait_until_over(&name, id));
        over.await.unwrap().unwrap();
        let (interrupt, interrupted) = watch::channel(false);
        let controls = Controls {
            interrupt,
            terminal: terminal::channel().1,
            changes: changes::Shared::default(),
            takes_slot: true,
            _work: scheduler.supervisor().room().work(),
        };
        if let Some(running) = scheduler.running().as_mut() {
            running.controls.insert((project.clone(), id), controls);
        }
        let events = store.events(id).unwrap();

        let stopped = scheduler.stop(project, id).await;

        assert_eq!(
            stopped.unwrap_err().to_string(),
            format!(
                "task {id} is error; only a preparing, running, or verifying task can be stopped"
            )
        );
        assert!(!*interrupted.borrow());
        assert_eq!(store.events(id).unwrap(), events);
    }
}
