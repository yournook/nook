use nook_protocol::event::{Event, MergeHeld, Origin};

use super::{Controls, Scheduler};
use crate::Error;
use crate::records::task::{Seen, TaskId, TaskState};
use crate::repository::changes::ChangesSoFar;
use crate::repository::project::{ProjectName, Registry};
use crate::run::talk::Follower;
use crate::run::terminal::{Attachment, Terminal, TerminalSize};
use nook_protocol::chat::AgentOf;
#[cfg(doc)]
use nook_protocol::protocol::Request;

impl Scheduler {
    /// Any number of clients can be attached. All of them see the same and can type, and the size
    /// is that of the one who came or typed last.
    pub async fn attach(
        &self,
        project: ProjectName,
        id: TaskId,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        let terminal = self.terminal_of(project.clone(), id).await?;
        self.note_who_types(&project, id).await?;
        Ok(terminal.attach(size))
    }

    /// The conversation from its start, see [`Request::FollowChat`].
    pub async fn follow_chat(&self, of: AgentOf, last: usize) -> Result<Follower, Error> {
        let terminal = match of {
            AgentOf::Task { project, task } => self.terminal_of(project, task).await?,
            AgentOf::Lead(of) => self.terminal_of_lead(&of).await?,
        };
        Follower::new(terminal, last)
    }

    /// For a person, or for what is surely theirs.
    pub(crate) async fn talk_with(&self, of: AgentOf) -> Result<Terminal, Error> {
        match of {
            AgentOf::Lead(of) => self.terminal_of_lead(&of).await,
            AgentOf::Task { project, task } => {
                self.blocking(move |this| {
                    let states = [TaskState::Running];
                    this.in_session(&project, task.into(), &states, |it| it.terminal.clone())
                })
                .await
            }
        }
    }

    /// Waits until the task has started.
    async fn terminal_of(&self, project: ProjectName, id: TaskId) -> Result<Terminal, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // Subscribed before the state is read, so that no start is missed.
        let mut recorded = self.0.stores.subscribe(&project);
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
                Some(terminal) => return Ok(terminal),
                None if state.is_pending() => {}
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

    /// What a lead types is not recorded, so it counts as soon as it can type.
    async fn note_who_types(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        if !self.is_for_a_lead() {
            return Ok(());
        }
        let project = project.clone();
        self.blocking(move |this| {
            let mut store = this.open_store(&project)?;
            let hold = Event::MergeHeld(MergeHeld::because(Origin::Lead));
            store.record_checked(id, |_| Ok(Some(hold))).map(drop)
        })
        .await
    }

    /// Returns without waiting for the end. The task goes on as if the agent had exited with code
    /// 0.
    pub async fn finish_session(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
    ) -> Result<(), Error> {
        let seen = seen.into();
        self.blocking(move |this| {
            this.in_session(&project, seen, &[TaskState::Running], |controls| {
                controls.terminal.finish();
            })
        })
        .await
    }

    /// What the task has changed, committed or not, with the number of the computation that found
    /// it. Left out if it is the same as at the computation `known`.
    ///
    /// However many clients ask, the worktree is looked at once in a while. The answer is also
    /// there while the gates run.
    pub(crate) async fn changes_so_far(
        &self,
        project: ProjectName,
        id: TaskId,
        known: Option<u64>,
    ) -> Result<(u64, Option<ChangesSoFar>), Error> {
        self.blocking(move |this| {
            let states = [TaskState::Running, TaskState::Verifying];
            let changes = this.in_session(&project, id.into(), &states, |controls| {
                controls.changes.clone()
            })?;
            let mut changes = changes.lock().expect("comparing files does not panic");
            match changes.as_mut() {
                Some(changes) => changes.since(known),
                None => Ok((0, None)),
            }
        })
        .await
    }

    /// The task has to be in one of the `states`.
    fn in_session<T>(
        &self,
        project: &ProjectName,
        seen: Seen,
        states: &[TaskState],
        with: impl FnOnce(&Controls) -> T,
    ) -> Result<T, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let store = self.open_store(project)?;
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        let id = seen.task;
        let task = store.task(id)?;
        seen.ensure_still(&task)?;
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

#[cfg(test)]
mod tests;
