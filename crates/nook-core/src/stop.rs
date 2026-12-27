//! Stopping a project, so that no agent and no gate starts in it until a person starts it
//! again.
//!
//! The stop is kept in the event store of the project, so it holds for the next daemon too.
//! The store refuses each event with which something would start ([`lets_start`]), whoever
//! asks, and starts no queued task. What runs already goes on to its end. A task that then
//! comes to its agent or its next gate [waits](wait_until_started) there without a change of
//! its state, because a stop never ends a task.
//!
//! Nook stops a project by itself if the shared Git settings changed while a task ran, see
//! [`crate::refs`], because every later task would run with them.

use std::fmt;
use std::pin::Pin;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{Event, unix_millis};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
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
pub(crate) fn lets_start(event: &Event) -> bool {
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

/// Waits while the project of `store` is stopped. `step` is what comes next in the task.
///
/// # Errors
///
/// Fails if `cancel` completes or the daemon stops before the project is started again, and if
/// the event store cannot be read.
pub(crate) async fn wait_until_started(
    supervisor: &Supervisor,
    store: &mut EventStore,
    step: &str,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<(), Error> {
    // Subscribed before the stop is read, so that no start is missed.
    let mut recorded = store.subscribe();
    while store.stop()?.is_some() {
        let _rests = supervisor.room().rest();
        tokio::select! {
            biased;
            () = cancel.as_mut() => {
                return Err(Error::Interrupted { step: step.to_owned() });
            }
            () = supervisor.stopping() => return Err(Error::daemon_stopping()),
            changed = recorded.changed() => changed.expect("the store keeps the sender"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
