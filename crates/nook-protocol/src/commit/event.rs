//! What is recorded about the commit and the changes of a task.

use serde::{Deserialize, Serialize};

/// The data of [`Event::CommitRecorded`](crate::event::Event::CommitRecorded). The code state to
/// verify was recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecorded {
    /// The commit that holds the task's changes.
    pub commit: String,
    /// Whether nook made the commit. `false` means there were no changes left
    /// to commit and `commit` is the head of the task branch as it was.
    pub created: bool,
}

/// The data of [`Event::DiffSummaryRecorded`](crate::event::Event::DiffSummaryRecorded). The
/// changes of the task against its base were recorded.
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

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{CommitRecorded, DiffSummary, FileChange};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_diff() -> DiffSummary {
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

    #[must_use]
    pub fn all() -> Vec<Response> {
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
