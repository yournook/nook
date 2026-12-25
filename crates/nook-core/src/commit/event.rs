//! What is recorded about the commit and the changes of a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{BuiltOn, Event};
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
    /// the commit, and its changes.
    pub(crate) fn record_result(
        &mut self,
        id: TaskId,
        taken: Option<BuiltOn>,
        commit: &CommitRecorded,
        summary: &DiffSummary,
    ) -> Result<(), Error> {
        let mut events: Vec<Event> = taken.map(Event::ChangesTaken).into_iter().collect();
        events.push(Event::CommitRecorded(commit.clone()));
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
mod tests {
    use super::CommitRecorded;
    use super::samples::sample_diff;
    use crate::event::{BuiltOn, Event};
    use crate::store::fixture::{Fixture, created};

    #[test]
    fn what_a_run_came_to_is_recorded_as_a_whole_or_not_at_all() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let commit = CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        };
        let taken = BuiltOn {
            start: "ba5e".to_owned(),
            of: Vec::new(),
            from_github: None,
        };
        let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                       WHEN NEW.kind = 'diff_summary_recorded'
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
        store.conn().execute_batch(refuses).unwrap();
        let recorded = store.record_result(id, Some(taken.clone()), &commit, &sample_diff());
        recorded.unwrap_err();
        assert_eq!(store.events(id).unwrap().len(), 1);

        let accepts = store.conn().execute_batch("DROP TRIGGER refusal");
        accepts.unwrap();
        let recorded = store.record_result(id, Some(taken.clone()), &commit, &sample_diff());
        recorded.unwrap();
        let events = store.events(id).unwrap().into_iter().skip(1);
        let events: Vec<_> = events.map(|recorded| recorded.event).collect();
        let expected = [
            Event::ChangesTaken(taken),
            Event::CommitRecorded(commit),
            Event::DiffSummaryRecorded(sample_diff()),
        ];
        assert_eq!(events, expected);
    }
}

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
