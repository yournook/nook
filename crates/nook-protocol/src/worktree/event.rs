use serde::{Deserialize, Serialize};

use crate::task::TaskId;
use crate::worktree::drop_task::short;

/// Recorded once, also for a task that runs several times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreated {
    /// The task branch started at it, and the changes of every run are counted against it.
    pub base_commit: String,
    /// The commit has their changes, because this task needs them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contains: Vec<TaskId>,
    /// The commit that GitHub named, if the task started with it because the base branch here did
    /// not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_github: Option<String>,
}

/// The data of [`Event::ChangesKept`](crate::event::Event::ChangesKept), recorded before the
/// worktree goes. Something changed in it after everything was committed, such as while its
/// teardown ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesKept {
    pub commit: String,
    /// The full name of the ref that keeps the commit, such as `refs/nook/kept/7/0123456789ab`.
    /// Nook neither pushes nor deletes it.
    pub reference: String,
}

impl ChangesKept {
    /// Where the changes are, and how to look at them.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "what changed in the worktree while nook closed the task is in commit {}; look at it \
             with git show {}",
            short(&self.commit),
            self.reference
        )
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{ChangesKept, WorktreeCreated};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    #[must_use]
    pub fn sample_kept() -> ChangesKept {
        ChangesKept {
            commit: "0123456789abcdef".to_owned(),
            reference: "refs/nook/kept/7/0123456789ab".to_owned(),
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        let created = WorktreeCreated {
            base_commit: "ba5e".to_owned(),
            contains: vec![TaskId::new(5).unwrap(), TaskId::new(6).unwrap()],
            from_github: Some("ba5e2".to_owned()),
        };
        vec![
            sample_recorded(20, Event::WorktreeCreated(created)),
            sample_recorded(77, Event::ChangesKept(sample_kept())),
        ]
    }
}
