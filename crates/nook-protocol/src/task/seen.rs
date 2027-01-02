//! What a person decides about a task is for the run that they saw. Until the daemon hears of it,
//! the task can have gone on: in another window or on another device, or because nook started it
//! again by itself. The same happens if a request is sent again because its answer got lost.

use super::{Task, TaskId};
use crate::Error;

/// A task as whoever asks for something saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub task: TaskId,
    /// As in [`Task::runs`]. `None` means the task as it is now, whatever its run is.
    pub run: Option<u32>,
}

impl From<TaskId> for Seen {
    fn from(task: TaskId) -> Self {
        Self { task, run: None }
    }
}

impl Seen {
    /// Fails if the task is at another run by `now`. One that is queued to run again is at the
    /// next run already. Whoever acts on the task asks this under the lock that keeps it from
    /// running again.
    pub fn ensure_still(self, now: &Task) -> Result<(), Error> {
        match self.run {
            Some(shown) if shown != now.runs => Err(Error::TaskRanAgain {
                id: now.id,
                last: now.runs,
                state: now.state,
            }),
            _ => Ok(()),
        }
    }

    /// Like [`Self::ensure_still`], for a request that only ends the work on the task. Whoever asks
    /// for that means also the runs that nook has begun by itself since the one that they saw: to
    /// them, the task never stopped working.
    pub fn ensure_same_work(self, now: &Task) -> Result<(), Error> {
        let asked = now.runs.saturating_sub(now.unasked_runs);
        match self.run {
            Some(shown) if (asked..=now.runs).contains(&shown) => Ok(()),
            _ => self.ensure_still(now),
        }
    }
}

#[cfg(test)]
mod tests;
