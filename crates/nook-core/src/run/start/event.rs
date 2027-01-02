use nook_protocol::base::StartedBase;
use nook_protocol::event::{BuiltOn, Event, StateChanged, WorktreeCreated};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::Trigger;

pub use nook_protocol::start::event::*;

impl EventStore {
    pub fn record_start_found(&mut self, id: TaskId, built_on: BuiltOn) -> Result<(), Error> {
        self.record(id, Event::StartFound(built_on))
    }

    /// Records the worktree together with the changes that its branch has, all or nothing.
    /// `base` is why it starts there, if that is known.
    pub(crate) fn record_worktree_at(
        &mut self,
        id: TaskId,
        built_on: BuiltOn,
        base: Option<StartedBase>,
    ) -> Result<(), Error> {
        let mut events = vec![Event::WorktreeCreated(WorktreeCreated {
            base_commit: built_on.start.clone(),
            contains: built_on.of.iter().map(|of| of.task).collect(),
            from_github: built_on.from_github.clone(),
            base,
        })];
        if !built_on.of.is_empty() {
            events.push(Event::ChangesTaken(built_on));
        }
        self.record_if(id, events, |_| true)
    }

    /// Unless it was interrupted meanwhile.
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
