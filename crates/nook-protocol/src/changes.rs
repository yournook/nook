//! What an interactive agent has changed so far, as clients see it.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::protocol::base64_text;

/// The shortest time between two computations.
pub const INTERVAL: Duration = Duration::from_secs(1);

/// A larger file is named, but its lines are not shown.
pub const MAX_FILE: u64 = 1024 * 1024;

/// What the agent of a conversation has changed so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesSoFar {
    /// The changed files, ordered by path. With a lot of changes, some are left out.
    pub files: Vec<FileSoFar>,
    /// How many files have changed, also those that are left out. Ignored files do
    /// not count.
    pub total: u64,
}

/// A file in [`ChangesSoFar`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSoFar {
    /// The path, relative to the root of the worktree. Git escapes special characters.
    pub path: String,
    /// What happened to it. A renamed file is a deleted and an added one.
    pub change: Change,
    /// Its lines, or why they are not there.
    pub content: Content,
}

/// What happened to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// It is new.
    Added,
    /// It was there before.
    Modified,
    /// It is gone.
    Deleted,
}

/// The lines of a changed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Content {
    /// The lines that changed.
    Lines {
        /// The number of added lines.
        added: u64,
        /// The number of deleted lines.
        deleted: u64,
        /// The hunks, and before them a change of the mode.
        #[serde(with = "base64_text")]
        patch: Vec<u8>,
    },
    /// It is binary, or it was larger than [`MAX_FILE`].
    Binary,
    /// It is larger than [`MAX_FILE`].
    TooLarge {
        /// Its size.
        bytes: u64,
    },
    /// It is a directory with a Git repository of its own.
    Repository,
    /// It cannot be read.
    Unreadable,
}
