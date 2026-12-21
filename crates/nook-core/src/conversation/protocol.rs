//! What a client sends to talk with the agent about a task that has stopped.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Starts a conversation with the agent about a task that has stopped, in the
/// worktree of the task, also if every slot is in use. It answers
/// [`Response::Task`] with the task, which is then Running, and
/// [`Request::Attach`] gives access to the terminal. It is refused, and changes
/// nothing, if the task has not stopped or is cleaned, or if its agent cannot run
/// interactively.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartConversation {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
}

impl StartConversation {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .start_conversation(self.project, self.task)
            .await
            .map(Response::from)
    }
}
