//! What is recorded about the worktree of a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::WorktreeCreated`]. The branch and the worktree of the task were
/// created. Recorded once, also for a task that runs several times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreated {
    /// The commit that the task branch started at, which the changes of every run
    /// are counted against.
    pub base_commit: String,
    /// The tasks whose changes that commit has, because this one needs them. Empty in
    /// events older than this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contains: Vec<TaskId>,
    /// The commit of the base branch that GitHub named, if the task started with it because
    /// the branch here did not have it. `None` in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_github: Option<String>,
}

impl EventStore {
    /// Records that the branch and the worktree of a task were created.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn record_worktree_created(
        &mut self,
        id: TaskId,
        created: WorktreeCreated,
    ) -> Result<(), Error> {
        self.record(id, Event::WorktreeCreated(created))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::WorktreeCreated;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            20,
            Event::WorktreeCreated(WorktreeCreated {
                base_commit: "ba5e".to_owned(),
                contains: vec![TaskId::new(5).unwrap(), TaskId::new(6).unwrap()],
                from_github: Some("ba5e2".to_owned()),
            }),
        )]
    }
}
