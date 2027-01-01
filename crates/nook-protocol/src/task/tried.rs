use serde::{Deserialize, Serialize};

use super::{Task, TaskState};
use crate::event::StateChanged;

/// How the last run tried to help a task that had failed. See [`Task::did_not_help`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tried {
    /// The person confirmed it.
    Fix,
    /// An agent that worked alone.
    Agent,
    /// With the person.
    Conversation,
    /// No agent ran.
    Gates,
    /// The agent was to fix something and changed nothing, so no gate ran.
    NothingChanged,
}

impl Tried {
    /// For a run that begins, if there is something that it can help with.
    fn beginning(change: &StateChanged, has_failing_gate: bool) -> Option<Self> {
        let Some(retry) = &change.retry else {
            return has_failing_gate.then_some(if change.to == TaskState::Verifying {
                Self::Gates
            } else {
                Self::Agent
            });
        };
        match (retry.fix.is_empty(), retry.interactive) {
            (false, _) => Some(Self::Fix),
            (true, interactive) => has_failing_gate.then_some(if interactive {
                Self::Conversation
            } else {
                Self::Agent
            }),
        }
    }
}

impl Task {
    /// Before the state and the retries take in the `change`.
    pub(super) fn keep_what_is_tried(&mut self, change: &StateChanged) {
        if change.asks_to_solve() {
            return;
        }
        if change.starts_run() {
            self.tried = Tried::beginning(change, self.retries.has_failing_gate());
        } else if change.to.is_finished() {
            let came_to_nothing = change.back_from.is_some() || change.conversation_gone;
            let is_end = !change.from.is_finished() && change.to == TaskState::Failed;
            self.tried = self.tried.filter(|_| is_end && !came_to_nothing);
            if change.goes_back() && self.tried.is_some() {
                self.tried = Some(Tried::NothingChanged);
            }
        }
    }

    /// What the last run was, if the task is Failed for the same reason as before it: nothing was
    /// changed, or the same gate did not pass again. [`Task::state_since`] says when it ended.
    #[must_use]
    pub fn did_not_help(&self) -> Option<Tried> {
        let tried = self.tried.filter(|_| self.state == TaskState::Failed)?;
        let is_same = tried == Tried::NothingChanged || self.retries.has_failed_twice();
        is_same.then_some(tried)
    }
}

#[cfg(test)]
mod tests;
