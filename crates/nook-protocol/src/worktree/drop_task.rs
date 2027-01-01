use serde::{Deserialize, Serialize};

/// Dropping always keeps the branch. Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropOutcome {
    /// The task had never run, so nothing existed in git.
    Cancelled,
    WorktreeRemoved {
        /// The commit on the branch that now holds what was not committed, if anything.
        saved: Option<String>,
    },
    NoWorktree,
}

impl DropOutcome {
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
