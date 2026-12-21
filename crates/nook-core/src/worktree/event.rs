//! What is recorded about the worktree of a task.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;

/// The data of [`Event::WorktreeCreated`]. The branch and the worktree of the task were
/// created. Recorded once, also for a task that runs several times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreated {
    /// The commit that the task branch started at, which the changes of every run
    /// are counted against.
    pub base_commit: String,
}
