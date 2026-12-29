//! What is recorded about the commit and the changes of a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::earlier::event::UpdateConflict;
use crate::event::{BuiltOn, CommitsFound, Event};
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::CommitRecorded`]. The code state to verify was recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecorded {
    /// The commit that holds the task's changes.
    pub commit: String,
    /// Whether nook made the commit. `false` means there were no changes left
    /// to commit and `commit` is the head of the task branch as it was.
    pub created: bool,
}

/// The data of [`Event::DiffSummaryRecorded`]. The changes of the task against its base were
/// recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    /// The commit the changes are counted against.
    pub base_commit: String,
    /// Every changed file.
    pub files: Vec<FileChange>,
}

/// One changed file in a [`DiffSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// The path of the file, relative to the repository root.
    pub path: String,
    /// Whether the base does not have the file.
    pub is_new: bool,
    /// Lines added, or `None` for a binary file.
    pub added: Option<u64>,
    /// Lines deleted, or `None` for a binary file.
    pub deleted: Option<u64>,
}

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

#[cfg(test)]
pub(crate) mod samples {
    use super::{CommitRecorded, DiffSummary, FileChange};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_diff() -> DiffSummary {
        DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: vec![FileChange {
                path: "src/lib.rs".to_owned(),
                is_new: true,
                added: Some(10),
                deleted: Some(2),
            }],
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                9,
                Event::CommitRecorded(CommitRecorded {
                    commit: "c0ffee".to_owned(),
                    created: true,
                }),
            ),
            sample_recorded(10, Event::DiffSummaryRecorded(sample_diff())),
        ]
    }
}
