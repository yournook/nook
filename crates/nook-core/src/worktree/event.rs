//! What is recorded about the worktree of a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

/// The data of [`Event::WorktreeCreated`]. The branch and the worktree of the task were
/// created. Recorded once, also for a task that runs several times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreated {
    /// The commit that the task branch started at, which the changes of every run
    /// are counted against.
    pub base_commit: String,
}

impl EventStore {
    /// Records that the branch and the worktree of a task were created.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_worktree_created(
        &mut self,
        id: TaskId,
        created: WorktreeCreated,
    ) -> Result<(), Error> {
        self.record(id, &Event::WorktreeCreated(created))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::WorktreeCreated;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(
            20,
            Event::WorktreeCreated(WorktreeCreated {
                base_commit: "ba5e".to_owned(),
            }),
        )]
    }
}
