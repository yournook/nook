//! What still holds for a task whose agent was to go on in its conversation and could not: that is
//! gone, or a variable in the environment stands in the way, without which it goes on again.
//!
//! The task is Failed then, whatever it was when the user resumed it, but nothing was done to
//! its commit. So what may be done with it is what was allowed before, and a rejection holds.

use serde::{Deserialize, Serialize};

use crate::event::StateChanged;
use crate::task::{Task, TaskState};

/// What a task was when the user resumed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeforeResume {
    /// The state that it had.
    pub state: TaskState,
    /// Why it had that state.
    pub reason: String,
    /// The state before that one.
    pub previous_state: Option<TaskState>,
}

impl Task {
    /// The state that says what may be done with the commit of the task. It differs from
    /// `state` only if the conversation of a resumed task could not go on: the state is Failed
    /// then, and this is the one that the task was resumed from.
    #[must_use]
    pub fn verdict_state(&self) -> TaskState {
        self.lost().map_or(self.state, |before| before.state)
    }

    /// Why a person rejected the task, if they did and nothing was done to it since.
    #[must_use]
    pub fn rejection(&self) -> Option<&str> {
        let (state, reason, previous) = match self.lost() {
            Some(before) => (before.state, &before.reason, before.previous_state),
            None => (self.state, &self.reason, self.previous_state),
        };
        let is_rejected = (state, previous) == (TaskState::Failed, Some(TaskState::NeedsReview));
        is_rejected.then_some(reason)
    }

    /// What the task is, for an error that says why something cannot be done with it.
    #[must_use]
    pub fn describe_state(&self) -> String {
        let (state, verdict) = (self.state, self.verdict_state());
        if state == verdict {
            format!("is {state}")
        } else {
            format!("is {state}, and was {verdict} before its conversation could not go on")
        }
    }

    /// What the task was before a resume, if its conversation could not go on in that.
    #[must_use]
    pub fn lost(&self) -> Option<&BeforeResume> {
        let before = self.before_resume.as_deref();
        before.filter(|_| self.state == TaskState::Failed)
    }

    /// Takes in what `change`, which has not changed the task yet, means for `before_resume`.
    pub(super) fn keep_before_resume(&mut self, change: &StateChanged) {
        if change.resumes {
            // Of a task that was resumed in vain before, what it was the first time.
            let before = self.lost().cloned().unwrap_or_else(|| BeforeResume {
                state: self.state,
                reason: self.reason.clone(),
                previous_state: self.previous_state,
            });
            self.before_resume = Some(Box::new(before));
        } else if change.to.is_finished() && !(change.to == TaskState::Failed && change.goes_back())
        {
            self.before_resume = None;
        }
    }
}
