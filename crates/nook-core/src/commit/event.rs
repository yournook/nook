//! What is recorded about the commit and the changes of a task.

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
use crate::subscription::TaskOverview;
#[cfg(doc)]
use crate::task::TaskError;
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

impl CommitRecorded {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview {
            overview.commit = Some(self.commit);
        }
    }

    /// Changes the row of the task `id`.
    pub(crate) fn apply_to_table(&self, conn: &Connection, id: TaskId) -> rusqlite::Result<()> {
        conn.execute(
            "UPDATE tasks SET commit_hash = ?2 WHERE id = ?1",
            params![id, self.commit],
        )?;
        Ok(())
    }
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

impl DiffSummary {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(&self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview
            && self.files.is_empty()
        {
            overview.commit = None;
        }
    }

    /// Changes the row of the task `id`.
    pub(crate) fn apply_to_table(&self, conn: &Connection, id: TaskId) -> rusqlite::Result<()> {
        if self.files.is_empty() {
            conn.execute(
                "UPDATE tasks SET commit_hash = NULL WHERE id = ?1",
                params![id],
            )?;
        }
        Ok(())
    }
}

/// One changed file in a [`DiffSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// The path of the file, relative to the repository root.
    pub path: String,
    /// Lines added, or `None` for a binary file.
    pub added: Option<u64>,
    /// Lines deleted, or `None` for a binary file.
    pub deleted: Option<u64>,
}

impl EventStore {
    /// Records the commit that holds the changes of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_commit(&mut self, id: TaskId, commit: CommitRecorded) -> Result<(), Error> {
        self.record(id, &Event::CommitRecorded(commit))
    }

    /// Records the changes of a task against its base.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_diff_summary(&mut self, id: TaskId, summary: DiffSummary) -> Result<(), Error> {
        self.record(id, &Event::DiffSummaryRecorded(summary))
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
