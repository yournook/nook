//! Recording the commit and the changes of a task in the event store.

use nook_protocol::event::{BuiltOn, CommitsFound, Event};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::run::earlier::event::UpdateConflict;

pub use nook_protocol::commit::event::*;

impl EventStore {
    /// Records what a run of a task came to, all or nothing, because a daemon that starts after a
    /// crash checks it as it is: the earlier changes that the branch has now, if they are others,
    /// with the conflict that they do not end, the commit, what was `found` about the commits by hand
    /// that it has, if that is new, and its changes.
    pub(crate) fn record_result(
        &mut self,
        id: TaskId,
        taken: Option<(BuiltOn, Option<UpdateConflict>)>,
        (commit, found): (&CommitRecorded, Option<CommitsFound>),
        summary: &DiffSummary,
    ) -> Result<(), Error> {
        let mut events = Vec::new();
        if let Some((taken, unsolved)) = taken {
            events.push(Event::ChangesTaken(taken));
            // After that, because it ends every conflict.
            events.extend(unsolved.map(|conflict| Event::UpdateConflicted(Box::new(conflict))));
        }
        events.push(Event::CommitRecorded(commit.clone()));
        events.extend(found.map(Event::CommitsFound));
        events.push(Event::DiffSummaryRecorded(summary.clone()));
        self.record_if(id, events, |_| true)
    }

    /// Records the commit that holds the changes of a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_commit(&mut self, id: TaskId, commit: CommitRecorded) -> Result<(), Error> {
        self.record(id, Event::CommitRecorded(commit))
    }

    /// Records the changes of a task against its base.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_diff_summary(&mut self, id: TaskId, summary: DiffSummary) -> Result<(), Error> {
        self.record(id, Event::DiffSummaryRecorded(summary))
    }
}

#[cfg(test)]
mod tests;
