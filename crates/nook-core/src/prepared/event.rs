//! What is recorded about a prepared worktree.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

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

impl EventStore {
    /// Records what nook put in the worktree of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_prepared(
        &mut self,
        id: TaskId,
        prepared: WorktreePrepared,
    ) -> Result<(), Error> {
        self.record(id, &Event::WorktreePrepared(prepared))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{CopiedFile, SharedLink, WorktreePrepared};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            12,
            Event::WorktreePrepared(WorktreePrepared {
                copied: vec![CopiedFile {
                    path: ".env".into(),
                    sha256: "5ec2e7".to_owned(),
                }],
                shared: vec![SharedLink {
                    path: "target".into(),
                    target: "/repo/target".into(),
                }],
            }),
        )]
    }
}
