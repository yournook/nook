//! Recording that a task [takes in](crate::taken_in) another one.

use super::EventStore;
use crate::Error;
use crate::earlier::event::UpdateConflict;
use crate::event::{Event, StateChanged};
use crate::taken_in::Merging;
use crate::taken_in::event::TaskTakenIn;
use crate::task::{Task, TaskId};

impl EventStore {
    /// Lets the task `id` come after `other`, whose pull request goes into the branch `base`, and
    /// records with that their `conflict` and the `change` that asks the agent to solve it.
    ///
    /// All of it is decided in the transaction that records it, and nothing is recorded if one part
    /// does not hold anymore: the pull request is still about to be merged with the same commit, the
    /// task may take it in and has the commit that conflicts, and the tasks do not wait for each other
    /// in a circle then. Returns the task, or `None` if nothing was recorded.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectStopped`] if the project is stopped.
    pub(crate) fn take_in_task(
        &mut self,
        id: TaskId,
        base: &str,
        other: &Merging,
        conflict: UpdateConflict,
        change: StateChanged,
    ) -> Result<Option<Task>, Error> {
        self.append(|tasks| {
            let task = tasks.task(id)?;
            let is_same =
                (task.state, task.commit.as_ref()) == (change.from, Some(&conflict.commit));
            let may = is_same && task.may_take_in();
            if !may || !Merging::others(&tasks.tasks, id, base).contains(other) {
                return Ok(None);
            }
            let after: Vec<_> = task.after.iter().copied().chain([other.task]).collect();
            if let Some(circle) = tasks.circle(id, &after) {
                tracing::info!(task = %id, circle, "took no task in, because of a circle");
                return Ok(None);
            }
            let taken = TaskTakenIn {
                task: other.task,
                pull_request: other.pull_request,
                commit: other.commit.clone(),
                files: conflict.files.clone(),
            };
            let events = vec![
                Event::TaskTakenIn(taken),
                Event::UpdateConflicted(Box::new(conflict)),
                Event::StateChanged(change),
            ];
            Ok(Some((id, events)))
        })
    }
}

#[cfg(test)]
mod tests;
