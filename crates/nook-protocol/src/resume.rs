//! What a resume would do for a task, and why it cannot.

use serde::{Deserialize, Serialize};

use crate::status::TaskDetails;
use crate::task::{TaskId, TaskState};

/// Whether a task in this state can be resumed.
///
/// # Errors
///
/// Fails, with the reason, if it cannot.
pub fn check_state(state: TaskState) -> Result<(), String> {
    let why = match state {
        TaskState::NeedsReview
        | TaskState::Passed
        | TaskState::Failed
        | TaskState::Error
        | TaskState::Dropped => return Ok(()),
        TaskState::Waiting | TaskState::Queued => "its agent has not started yet",
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => "it has not stopped",
        TaskState::Cleaned | TaskState::Merged => "it is closed",
    };
    Err(why.to_owned())
}

/// What the user is told who wanted to resume the task `id` in `state`, see `refuse`.
#[must_use]
pub fn refusal(id: TaskId, state: TaskState, why: &str) -> String {
    let retry = "in a new conversation";
    let instead = match state {
        TaskState::Failed | TaskState::Error | TaskState::Dropped => {
            format!("; `nook task retry {id}` runs its agent {retry}")
        }
        TaskState::NeedsReview => {
            format!("; to run its agent {retry}, reject it and then use `nook task retry {id}`")
        }
        TaskState::Passed => {
            format!("; talk about it in the terminal UI to start an agent {retry}")
        }
        _ => String::new(),
    };
    format!("task {id} cannot be resumed: {why}{instead}")
}

/// What a resume of a task does if the user writes nothing for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfResumed {
    /// The name of the agent that has the conversation, which is not always that of the last run.
    pub agent: String,
    /// Whether the user talks to it on a terminal.
    pub talks: bool,
    /// What the user wrote last, if no agent got it yet. The agent gets it then.
    pub prompt: Option<String>,
}

impl TaskDetails {
    /// Whether the task can be resumed now, and why if it cannot, for people. `None` if tasks in
    /// its state never can.
    #[must_use]
    pub fn about_resume(&self) -> Option<String> {
        check_state(self.task.state).ok()?;
        let why_not = self.cannot_resume.as_ref();
        Some(why_not.map_or_else(|| "yes".to_owned(), |why| format!("no, {why}")))
    }

    /// Why the task cannot be resumed now, and what the user can do instead, in the words with
    /// which the daemon refuses it. `None` if it can. The commands in it that are not from
    /// `cannot_resume` are for the machine of the daemon.
    #[must_use]
    pub fn refusal_to_resume(&self) -> Option<String> {
        let why = self.cannot_resume.as_ref()?;
        Some(refusal(self.task.id, self.task.state, why))
    }
}
