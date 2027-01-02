use serde::{Deserialize, Serialize};

/// The data of [`Event::CommitRecorded`](crate::event::Event::CommitRecorded).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecorded {
    pub commit: String,
    /// If this is `false`, there were no changes left to commit, and `commit` is the head of the
    /// task branch as it was.
    pub created: bool,
}

/// The data of [`Event::DiffSummaryRecorded`](crate::event::Event::DiffSummaryRecorded).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    pub base_commit: String,
    pub files: Vec<FileChange>,
    /// The message of one of the commits since `base_commit` tells GitHub to run no checks. `None`
    /// if nobody can tell what one of them says, or if an older Nook recorded this, because it did
    /// not look.
    #[serde(default)]
    pub skips_ci: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    /// Whether the base does not have the file.
    pub is_new: bool,
    /// This is `None` for a binary file.
    pub added: Option<u64>,
    /// This is `None` for a binary file.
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
            skips_ci: Some(false),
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
