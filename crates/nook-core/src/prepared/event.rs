//! What is recorded about a prepared worktree.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;

/// The data of [`Event::WorktreePrepared`]: what nook put in the worktree, so
/// that cleaning the task can tell it from the work of the agent. The last one counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePrepared {
    /// The files copied for `worktree.copy`.
    pub copied: Vec<CopiedFile>,
    /// The symlinks made for `worktree.shared`.
    pub shared: Vec<SharedLink>,
}

/// One copied file in [`WorktreePrepared`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedFile {
    /// The path of the file, relative to the worktree.
    pub path: PathBuf,
    /// The SHA-256 of its content when the preparation ended, in hexadecimal.
    pub sha256: String,
}

/// One symlink in [`WorktreePrepared`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLink {
    /// The path of the link, relative to the worktree.
    pub path: PathBuf,
    /// The directory it points to.
    pub target: PathBuf,
}
