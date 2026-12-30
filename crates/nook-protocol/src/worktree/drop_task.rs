//! What became of the worktree and the branch of a task that was given up.

use serde::{Deserialize, Serialize};

/// What dropping did to the worktree of a task. Dropping always keeps the branch.
///
/// Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropOutcome {
    /// The task was waiting or queued and had never run, so nothing existed in git.
    Cancelled,
    /// The worktree was removed.
    WorktreeRemoved {
        /// The commit on the branch that now holds what was not committed, if
        /// there was anything.
        saved: Option<String>,
    },
    /// The task had no worktree.
    NoWorktree,
}

impl DropOutcome {
    /// Says which commit holds what was not committed, if there was anything.
    #[must_use]
    pub fn saved(&self) -> Option<String> {
        match self {
            Self::WorktreeRemoved {
                saved: Some(commit),
            } => {
                let commit = short(commit);
                Some(format!("uncommitted changes are in commit {commit}"))
            }
            _ => None,
        }
    }
}

#[must_use]
pub fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}
