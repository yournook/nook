use nook_protocol::event::{BuiltOn, CommitsFound, Event, LineNotesFollowed};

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
        built_on: Option<(BuiltOn, Option<UpdateConflict>)>,
        (commit, found): (&CommitRecorded, Option<CommitsFound>),
        summary: &DiffSummary,
        lines: Option<LineNotesFollowed>,
    ) -> Result<(), Error> {
        let mut events =
            built_on.map_or_else(Vec::new, |(built_on, unsolved)| taken(built_on, unsolved));
        events.push(Event::CommitRecorded(commit.clone()));
        events.extend(found.map(Event::CommitsFound));
        events.push(Event::DiffSummaryRecorded(summary.clone()));
        events.extend(lines.map(Event::LineNotesFollowed));
        self.record_if(id, events, |_| true)
    }

    /// What the branch is built on was not known yet when its commit was recorded.
    pub(crate) fn record_start_found_later(
        &mut self,
        id: TaskId,
        (built_on, unsolved): (BuiltOn, Option<UpdateConflict>),
        summary: DiffSummary,
        lines: Option<LineNotesFollowed>,
    ) -> Result<(), Error> {
        let mut events = taken(built_on, unsolved);
        events.push(Event::DiffSummaryRecorded(summary));
        events.extend(lines.map(Event::LineNotesFollowed));
        self.record_if(id, events, |_| true)
    }

    pub fn record_commit(&mut self, id: TaskId, commit: CommitRecorded) -> Result<(), Error> {
        self.record(id, Event::CommitRecorded(commit))
    }

    pub fn record_diff_summary(&mut self, id: TaskId, summary: DiffSummary) -> Result<(), Error> {
        self.record(id, Event::DiffSummaryRecorded(summary))
    }
}

fn taken(built_on: BuiltOn, unsolved: Option<UpdateConflict>) -> Vec<Event> {
    let mut events = vec![Event::ChangesTaken(built_on)];
    // After that, because it ends every conflict.
    events.extend(unsolved.map(|conflict| Event::UpdateConflicted(Box::new(conflict))));
    events
}

#[cfg(test)]
mod tests;
