use nook_protocol::event::{BuiltOn, CommitsFound, Event};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::run::earlier::event::UpdateConflict;

pub use nook_protocol::commit::event::*;

impl EventStore {
    /// All or nothing, because a daemon that starts after a crash checks it as it is.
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

    pub fn record_commit(&mut self, id: TaskId, commit: CommitRecorded) -> Result<(), Error> {
        self.record(id, Event::CommitRecorded(commit))
    }

    pub fn record_diff_summary(&mut self, id: TaskId, summary: DiffSummary) -> Result<(), Error> {
        self.record(id, Event::DiffSummaryRecorded(summary))
    }
}

#[cfg(test)]
mod tests;
