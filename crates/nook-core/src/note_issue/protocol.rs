//! What a client sends to open an issue from the note of an agent.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::note_issue::IssueDraft;
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// Drafts an issue on GitHub from the note that the agent of a task left. Asks
/// nobody and changes nothing. It answers [`Response::IssueDraft`], or with what is
/// missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftIssue {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The run whose note it is from, or the last run with a note that has no
    /// issue if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u32>,
}

impl DraftIssue {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .draft_issue(self.project, self.task, self.run)
            .await
            .map(|draft| Response::IssueDraft(Box::new(draft)))
    }
}

/// Opens an issue on GitHub from a note. Sent only after the user has seen the
/// repository, the title, and the whole text, and refused if the note has an
/// issue or the repository is another one by now. It answers
/// [`Response::IssueOpened`] with the issue, which is recorded with the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenIssue {
    /// The project of the task.
    pub project: ProjectName,
    /// The ID of the task.
    pub task: TaskId,
    /// The [`IssueDraft`] as the user confirmed it. Its title and text are sent
    /// as they are.
    #[serde(flatten)]
    pub confirmed: IssueDraft,
}

impl OpenIssue {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .open_issue(self.project, self.task, self.confirmed)
            .await
            .map(Response::IssueOpened)
    }
}
