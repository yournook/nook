//! Sessions with an interactive agent, and what it changed in them.

use tokio::task::spawn_blocking;

use super::{Controls, Scheduler};
use crate::Error;
use crate::changes::ChangesSoFar;
use crate::project::{ProjectName, Registry};
use crate::task::{TaskId, TaskState};
use crate::terminal::{Attachment, TerminalSize};

impl Scheduler {
    /// Attaches a client to the terminal of the agent of an interactive task. The
    /// terminal gets the `size` of the client. Waits while the task is queued.
    ///
    /// Any number of clients can be attached. All of them see the same and can
    /// type, and the last one that gives a size decides about it.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if the task is not interactive, if it
    /// has ended, once the scheduler is closed, and if the event store cannot be read.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn attach(
        &self,
        project: ProjectName,
        id: TaskId,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // Subscribed before the state is read, so that no start is missed.
        let mut recorded = self.0.recorded.subscribe();
        loop {
            let (state, interactive) = self
                .with_store(&project, move |store| {
                    let task = store.task(id)?;
                    Ok((task.state, task.interactive))
                })
                .await?;
            if !interactive {
                return Err(not_interactive(id));
            }
            // A task leaves the queue while the lock is held, so one that is seen
            // as started here has its controls, or had them.
            let terminal = match self.running().as_ref() {
                Some(running) => running
                    .controls
                    .get(&(project.clone(), id))
                    .map(|controls| controls.terminal.clone()),
                None => return Err(Error::daemon_stopping()),
            };
            match terminal {
                Some(terminal) => return Ok(terminal.attach(size)),
                None if state == TaskState::Queued => {}
                None => {
                    return Err(Error::other(format!(
                        "task {id} is {state}; its session has ended"
                    )));
                }
            }
            recorded
                .changed()
                .await
                .expect("the scheduler keeps the sender");
        }
    }

    /// Ends the session of an interactive agent that runs, and returns without waiting
    /// for that. The task goes on to Verifying, as if the agent had exited with code
    /// 0. Nothing happens if the agent exits by itself meanwhile.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if the task is not interactive, if its
    /// agent does not run, once the scheduler is closed, and if the event store cannot be
    /// read.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn finish_session(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.in_session(&project, id, &[TaskState::Running], |controls| {
                controls.terminal.finish();
            })
        })
        .await
        .expect("finishing a session does not panic")
    }

    /// What the agent of an interactive task has changed since its session started,
    /// whether it committed it or not, with the number of the computation that found
    /// it. Left out if it is the same as at the computation `known`.
    ///
    /// However many clients ask, the worktree is looked at once in a while. The
    /// answer is also there while the gates run.
    ///
    /// # Errors
    ///
    /// Fails as [`finish_session`](Self::finish_session) does, and if the changes cannot
    /// be found out.
    ///
    /// # Panics
    ///
    /// Panics if an earlier computation panicked.
    pub async fn changes_so_far(
        &self,
        project: ProjectName,
        id: TaskId,
        known: Option<u64>,
    ) -> Result<(u64, Option<ChangesSoFar>), Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let states = [TaskState::Running, TaskState::Verifying];
            let changes =
                this.in_session(&project, id, &states, |controls| controls.changes.clone())?;
            let mut changes = changes.lock().expect("comparing files does not panic");
            match changes.as_mut() {
                Some(changes) => changes.since(known),
                // The agent is about to start.
                None => Ok((0, None)),
            }
        })
        .await
        .expect("reading the changes does not panic")
    }

    /// Calls `with` with what reaches the interactive task `id`, which has to be in one
    /// of the `states`.
    fn in_session<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        states: &[TaskState],
        with: impl FnOnce(&Controls) -> T,
    ) -> Result<T, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let store = self.open_store(project)?;
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        let task = store.task(id)?;
        if !task.interactive {
            return Err(not_interactive(id));
        }
        match running.controls.get(&(project.clone(), id)) {
            Some(controls) if states.contains(&task.state) => Ok(with(controls)),
            _ => Err(Error::other(format!(
                "task {id} is {}; no session runs",
                task.state
            ))),
        }
    }
}

fn not_interactive(id: TaskId) -> Error {
    Error::other(format!(
        "task {id} is not interactive, so there is no session to attach to"
    ))
}
