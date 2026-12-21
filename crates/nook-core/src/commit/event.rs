//! What is recorded about the commit and the changes of a task.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;
use crate::subscription::TaskOverview;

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
