//! No agent and no gate starts in a stopped project until a person starts it again.

use std::fmt;
use std::time::SystemTime;

use nook_words::{said_by_daemon, say};
use serde::{Deserialize, Serialize};

use crate::event::{Event, unix_millis};
use crate::task::TaskState;

/// It is the end of a sentence about the stop.
pub const HOW_TO_START: &str = "`nook project start` starts it again";

/// Why nook has stopped a project whose `nook.toml` is no longer that of GitHub in the `branch`.
#[must_use]
pub fn gates_changed(branch: &str) -> String {
    say!(
        "while an agent or a lead worked, the nook.toml in the branch {branch} here changed, and \
         GitHub does not have that change",
        branch
    )
}

/// As text, it is one sentence without its end.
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
    Nook,
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.by {
            StoppedBy::User => say!("the project is stopped"),
            StoppedBy::Nook => say!("nook stopped the project"),
        })?;
        match &self.reason {
            Some(reason) if self.by == StoppedBy::Nook => {
                write!(f, ": {}", said_by_daemon(reason))
            }
            Some(reason) => write!(f, ": {reason}"),
            None => Ok(()),
        }
    }
}

/// An agent that ended leaves its changes to be committed, so its task still gets to Verifying,
/// where each gate waits. The gates that a restarted daemon is to run again wait there too.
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
