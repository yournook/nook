//! That a project is stopped, so that no agent and no gate starts in it until a person starts
//! it again.

use std::fmt;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::{Event, unix_millis};
use crate::task::TaskState;

/// How to start a stopped project again, as the end of a sentence about the stop.
pub const HOW_TO_START: &str = "`nook project start` starts it again";

/// That a project is stopped, and why. As text, it is one sentence without its end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub by: StoppedBy,
    /// One line. A stop by Nook always has one.
    pub reason: Option<String>,
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoppedBy {
    User,
    /// Nook itself, because of what it found.
    Nook,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.by {
            StoppedBy::User => "the project is stopped",
            StoppedBy::Nook => "nook stopped the project",
        })?;
        match &self.reason {
            Some(reason) => write!(f, ": {reason}"),
            None => Ok(()),
        }
    }
}

/// Whether an agent or a gate runs because of `event`. An agent that ended leaves its changes
/// to be committed, so its task still gets to Verifying, where each gate waits. There the gates
/// that a restarted daemon is to run again wait too.
#[must_use]
pub fn lets_start(event: &Event) -> bool {
    match event {
        Event::TaskCreated(created) => created.state.is_active(),
        Event::StateChanged(change) => match change.to {
            TaskState::Preparing | TaskState::Running => true,
            TaskState::Verifying => {
                !matches!(change.from, TaskState::Running | TaskState::Verifying)
            }
            _ => false,
        },
        Event::CheckStarted(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
