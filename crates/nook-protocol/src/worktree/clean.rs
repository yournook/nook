use std::fmt;

use serde::{Deserialize, Serialize};

/// Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The task had never run, so nothing existed in git.
    Cancelled,
    /// The branch was merged.
    BranchDeleted,
    BranchKept(KeptBecause),
    NothingFound,
    /// Its pull request was merged with all that it has. If its branch was not deleted, the reason
    /// of the task says why.
    Merged {
        branch_deleted: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptBecause {
    /// The branch has commits that are not in the local branch `base`. The worktree is gone.
    Unmerged { base: String },
    /// Nothing was removed, and the branch may not be the task's own.
    WorktreeNotFound,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled before it started"),
            Self::BranchDeleted => {
                f.write_str("removed the worktree and deleted the merged branch")
            }
            Self::BranchKept(KeptBecause::Unmerged { base }) => write!(
                f,
                "removed the worktree and kept the branch because it has commits not merged into {base}"
            ),
            Self::BranchKept(KeptBecause::WorktreeNotFound) => {
                f.write_str("kept the branch because the task's worktree was not found")
            }
            Self::NothingFound => f.write_str("found no worktree or branch to remove"),
            Self::Merged { .. } => f.write_str("closed as merged"),
        }
    }
}
