//! Interrupting and stopping a task.

use super::Scheduler;
use crate::Error;
use crate::records::store::kept::StopOf;
use crate::repository::project::{ProjectName, Registry};
use crate::run::interruption::Interruption;

#[cfg(doc)]
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use nook_protocol::event::StateChanged;

impl Scheduler {
    /// Interrupts a task and returns without waiting for its end. An active
    /// task stops what it runs and ends in Error. A waiting or queued one is cancelled,
    /// so it ends in Cleaned without having started, unless it waits to run
    /// again: that one has a worktree, which [`clean`](Self::clean) removes. One
    /// that has ended is left as it is, but it is not resumed by itself: a client that waits for
    /// the end does not see that it was too late.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task waits to run again or has ended and will be retried, and as
    /// [`EventStore::change_state`] does.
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
        if let Some(controls) = running.controls.get(&(project, id))
            // A task that has just ended can still have its controls.
            && { &controls.interruption }.stop_task(|| store.keep_stop(StopOf::User, |of| of == id))
        {
            return Ok(());
        }
        // Read after that, so that an end which the stop came too late for is known.
        let task = store.task(id)?;
        if task.state.is_pending() {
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
        } else if task.can_decline_resume() {
            store.decline_resume(id)?;
        } else if task.planned_start().is_some() {
            return Err(Error::other(format!(
                "task {id} is {} already, and nook will retry it by itself; `nook task stop {id}` \
                 stops it once it runs again",
                task.state
            )));
        }
        Ok(())
    }

    /// Stops an active task: stops the process group of the step that runs,
    /// waits until the task has ended, and returns it. It is then in Error,
    /// unless it ended in another way before the step could be stopped.
    ///
    /// If only a conversation was stopped, after which the checks run by themselves, this does not
    /// wait for them, and returns the task Verifying. Another stop ends the checks.
    ///
    /// The run can go on for a moment after that: Nook still compares what the agent changed in
    /// the repository, which waits for whatever else works there. The user does not wait for that.
    ///
    /// # Errors
    ///
    /// Fails if the task has not started or has ended, once the scheduler is closed, and as
    /// [`Scheduler::wait`] does.
    pub async fn stop(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let name = project.clone();
        let interruption = self.blocking(move |this| this.interrupt_active(name, id));
        let interruption = interruption.await?;
        // Each record says that something is new, but the end of a run only that it is over.
        let recorded = self.0.stores.subscribe(project);
        tokio::select! {
            // First, because the checks can have ended by the time that this looks at the task.
            biased;
            task = interruption.conversation_stopped() => Ok(task),
            ended = self.until_ended(project, id, recorded) => ended,
        }
    }

    /// Stops the run of an active task, and returns what tells what came of that.
    pub(super) fn interrupt_active(
        &self,
        project: ProjectName,
        id: TaskId,
    ) -> Result<Interruption, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        if let Some(controls) = running.controls.get(&(project, id))
            // A task that has just ended can still have its controls. Its end does not know of this
            // stop, and Nook may start it again, so the user is told.
            && { &controls.interruption }.stop_task(|| store.keep_stop(StopOf::User, |of| of == id))
        {
            return Ok(controls.interruption.clone());
        }
        Err(not_stoppable(id, store.task(id)?.state))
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
mod tests;
