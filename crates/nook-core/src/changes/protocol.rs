//! What a client sends to see what an interactive agent has changed, and what it gets.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::changes::ChangesSoFar;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Asks what an interactive agent has changed since its session started, with and
/// without a commit. It answers [`Response::Changes`], and is refused if no session
/// runs and the gates after it do not run either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowChanges {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The `computation` of the last answer in this session.
    pub known: Option<u64>,
}

impl ShowChanges {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        let (computation, changes) = scheduler
            .changes_so_far(self.project, self.task, self.known)
            .await?;
        Ok(Response::Changes(ShownChanges {
            computation,
            changes,
        }))
    }
}

/// The answer to [`Request::ShowChanges`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownChanges {
    /// How often the daemon has computed the changes in this session.
    pub computation: u64,
    /// The changes, or `None` if they are still those that the client knows.
    pub changes: Option<ChangesSoFar>,
}
