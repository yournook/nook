//! A resume after a limit that ends before its agent starts: the daemon is killed or stopped during
//! the setup, the disk is full, the setup fails, or the account of the agent cannot be read.
//!
//! Nook began that run by itself, so nobody may be there to begin another one. The end of the run
//! therefore says that the task still waits. Each place that records such an end asks
//! [`EventStore::end_of_start`] for that. Whether a person stopped the task meanwhile is decided when
//! the end is recorded, as for every end after which Nook may go on by itself.

use crate::Error;
use crate::event::StateChanged;
use crate::limit_wait::LimitStep;
use crate::recovery::{boot_id, still_runs};
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};

impl StateChanged {
    /// This end of a run that Nook had begun after a limit, whose agent never started.
    fn still_waiting(self) -> Self {
        Self {
            // The agent did nothing that it could do better.
            failure: None,
            limit_step: Some(LimitStep::StillWaits),
            ..self
        }
    }
}

impl EventStore {
    /// `end` of the current run of the task `id`, after which the task waits as before if Nook had
    /// begun the run after a limit and its agent never started. Any other `end` stays as it is, also
    /// one that a person caused.
    ///
    /// # Errors
    ///
    /// Fails as [`EventStore::events`] does.
    pub(crate) fn end_of_start(
        &self,
        id: TaskId,
        end: StateChanged,
    ) -> Result<StateChanged, Error> {
        let is_resume = self.task(id)?.limit_wait.began_last();
        if !is_resume || end.to != TaskState::Error || end.interrupted {
            return Ok(end);
        }
        if self.history(id)?.agent_started() {
            return Ok(end);
        }
        Ok(end.still_waiting())
    }
}

/// Makes sure that nothing of the last start of `task` still runs, if Nook tries that again. Its
/// setup can be on a disk that does not answer, so that nobody could stop it.
///
/// # Errors
///
/// Fails if a process of it may still run. That can be over later.
pub(crate) fn ensure_over(task: &Task, history: &History) -> Result<(), Error> {
    let group = { history.process_group.as_ref() }.filter(|_| task.limit_wait.tries_again());
    let left = group.and_then(|group| still_runs(group, boot_id().ok().as_deref()));
    left.map_or(Ok(()), |why| Err(Error::other(why)))
}

#[cfg(test)]
mod tests;
