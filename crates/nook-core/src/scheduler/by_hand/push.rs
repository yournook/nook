//! Letting the gates run once a person has pushed what they committed, see [`pushed`].
//!
//! The run is the same as after `c`: it takes the commits over, in a slot and without an agent. If it
//! cannot start now, nothing is recorded. A later round tries again, first in the next one and then
//! less and less often, because each try starts Git. Why it waits is in the details of the task.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};

use super::refs;
use crate::Error;
use crate::by_hand::pushed;
use crate::config::load_project;
use crate::error::describe;
use crate::project::{Project, ProjectName};
use crate::recheck;
use crate::scheduler::Scheduler;
use crate::scheduler::run_again::{Again, Runs};
use crate::task::{Task, TaskId};
use crate::text::one_line;

/// The most rounds that are left out between two tries, so that one comes each minute.
const MOST_LEFT_OUT: u32 = 5;

/// The tasks whose gates could not start after a push.
pub(in crate::scheduler) type Waits = HashMap<(ProjectName, TaskId), Wait>;

/// Why the gates of a task could not start after a push.
#[derive(Debug)]
pub(in crate::scheduler) struct Wait {
    /// The commit that was pushed.
    commit: String,
    why: String,
    tries: u32,
    /// How many rounds to leave out.
    pause: u32,
}

impl Wait {
    /// After the try `before` for the same commit, if there was one.
    fn after(before: Option<&Self>, commit: String, why: String) -> Self {
        let tries = before.map_or(0, |before| before.tries) + 1;
        Self {
            commit,
            why,
            tries,
            pause: (2_u32.saturating_pow(tries - 1) - 1).min(MOST_LEFT_OUT),
        }
    }
}

impl Scheduler {
    /// Starts the gates of `task`, as it is now, if a person has pushed what its branch has, unless
    /// that was tried a moment ago. `on_remote` is where its branch is in `refs/remotes`.
    pub(super) fn follow_push(
        &self,
        project: &Project,
        task: &Task,
        on_remote: Option<&str>,
    ) -> Result<(), Error> {
        let (name, id) = (&project.name, task.id);
        let key = (name.clone(), id);
        let Some(commit) = pushed::may_start_gates(task, on_remote) else {
            self.push_waits().remove(&key);
            return Ok(());
        };
        if let Some(wait) = self.push_waits().get_mut(&key)
            && wait.commit == commit
            && wait.pause > 0
        {
            wait.pause -= 1;
            return Ok(());
        }
        if !pushed::starts_gates(task, &self.open_store(name)?.history(id)?, on_remote) {
            self.push_waits().remove(&key);
            return Ok(());
        }
        let started = self.take_over_pushed(project, task);
        let mut waits = self.push_waits();
        let before = waits.remove(&key).filter(|wait| wait.commit == commit);
        if let Err(error) = started {
            let why = one_line(&describe(&error));
            if before.as_ref().is_none_or(|before| before.why != why) {
                tracing::info!(task = %id, why, "the gates do not start after a push yet");
            }
            let wait = Wait::after(before.as_ref(), commit.to_owned(), why);
            waits.insert(key, wait);
        }
        Ok(())
    }

    /// Lets the gates of `task` run on what a person has pushed. Everything is looked at again: the
    /// refs here, and the rest before the run is recorded. What refuses a recheck refuses this too.
    fn take_over_pushed(&self, project: &Project, task: &Task) -> Result<Task, Error> {
        self.ensure_git(&load_project(&self.0.nook, &project.name)?.1.config)?;
        let refs = refs(&project.git_dir)?;
        let on_remote = refs.on_remote_of(task);
        self.run_again_if_over(&project.name, task.id, |task, history, _, _| {
            let found = task.by_hand.as_deref();
            let found = found.filter(|_| pushed::starts_gates(task, history, on_remote));
            let found = found.ok_or_else(|| {
                Error::other("something else happened to the task or its branch meanwhile")
            })?;
            recheck::ensure_checkable(task, history, &[])?;
            Ok(Again {
                reason: format!(
                    "the branch was pushed by hand, so the gates run on what it has now: {}",
                    found.describe()
                ),
                runs: Runs::TakeOver(found.clone()),
                rule: None,
                by_lead: None,
            })
        })
    }

    /// Why the gates of `task` have not started yet after its commits were pushed.
    pub(super) fn why_push_waits(&self, project: &ProjectName, task: &Task) -> Option<String> {
        let commit = &task.by_hand.as_ref()?.commit;
        let waits = self.push_waits();
        let wait = waits.get(&(project.clone(), task.id))?;
        (wait.commit == *commit).then(|| wait.why.clone())
    }

    fn push_waits(&self) -> MutexGuard<'_, Waits> {
        let waits = self.0.push_waits.lock();
        waits.unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
