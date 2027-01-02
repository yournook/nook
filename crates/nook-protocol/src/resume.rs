use serde::{Deserialize, Serialize};

use crate::status::TaskDetails;
use crate::task::{TaskId, TaskState};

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

#[must_use]
pub fn refusal(id: TaskId, state: TaskState, why: &str) -> String {
    let instead = match state {
        TaskState::Failed | TaskState::Error | TaskState::Dropped => {
            format!("; `nook task retry {id}` runs its agent in a new conversation")
        }
        TaskState::NeedsReview => {
            format!(
                "; to run its agent in a new conversation, reject it and then use \
                 `nook task retry {id}`"
            )
        }
        TaskState::Passed => {
            "; talk about it in the terminal UI to start an agent in a new conversation".to_owned()
        }
        _ => String::new(),
    };
    format!("task {id} cannot be resumed: {why}{instead}")
}

/// What a resume does if the user writes nothing for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfResumed {
    /// The one that has the conversation, which is not always that of the last run.
    pub agent: String,
    pub talks: bool,
    /// What the user wrote last, if no agent got it yet.
    pub prompt: Option<String>,
}

impl TaskDetails {
    /// `None` if tasks in its state can never be resumed.
    #[must_use]
    pub fn about_resume(&self) -> Option<String> {
        check_state(self.task.state).ok()?;
        let why_not = self.cannot_resume.as_ref();
        Some(why_not.map_or_else(|| "yes".to_owned(), |why| format!("no, {why}")))
    }

    /// In the words with which the daemon refuses it. The commands in it that are not from
    /// `cannot_resume` are for the machine of the daemon.
    #[must_use]
    pub fn refusal_to_resume(&self) -> Option<String> {
        let why = self.cannot_resume.as_ref()?;
        Some(refusal(self.task.id, self.task.state, why))
    }
}
