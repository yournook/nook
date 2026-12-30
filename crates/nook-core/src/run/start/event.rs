//! Recording where a task starts, and when it cannot, because the changes that it needs
//! conflict in the event store.

use nook_protocol::event::{BuiltOn, Event, StateChanged, WorktreeCreated};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::Trigger;

pub use nook_protocol::start::event::*;

impl EventStore {
    /// Records that the branch of the task `id` is about to be made at the start of `built_on`.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_start_found(&mut self, id: TaskId, built_on: BuiltOn) -> Result<(), Error> {
        self.record(id, Event::StartFound(built_on))
    }

    /// Records together that the worktree of the task `id` was made at the start of `built_on`,
    /// and which changes of the tasks that it needs the branch has.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_worktree_at(
        &mut self,
        id: TaskId,
        built_on: BuiltOn,
    ) -> Result<(), Error> {
        let mut events = vec![Event::WorktreeCreated(WorktreeCreated {
            base_commit: built_on.start.clone(),
            contains: built_on.of.iter().map(|of| of.task).collect(),
            from_github: built_on.from_github.clone(),
        })];
        if !built_on.of.is_empty() {
            events.push(Event::ChangesTaken(built_on));
        }
        self.record_if(id, events, |_| true)
    }

    /// Lets the Preparing task `id` wait because of `conflict`, unless it was interrupted
    /// meanwhile.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_start_conflict(
        &mut self,
        id: TaskId,
        conflict: StartConflict,
    ) -> Result<(), Error> {
        let from = TaskState::Preparing;
        let change = StateChanged::new(from, Trigger::ChangesConflict, conflict.to_string())?;
        let events = vec![
            Event::StateChanged(change),
            Event::StartConflicted(conflict),
        ];
        self.record_if(id, events, |task| task.state == from)
    }
}

#[cfg(test)]
mod tests;
