//! What the agent or the gate of a task that runs is doing now.

use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;
use crate::task_log::{self, LogFiles, Step};

/// How long there is no sign before a task says so. A build or an answer often takes some
/// seconds without a line.
const QUIET_AFTER: Duration = Duration::from_mins(1);

/// What the agent or the gate that runs is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// When it last printed something, in milliseconds since the epoch, or `None` if it
    /// has printed nothing yet.
    #[serde(rename = "last_output_ms", with = "unix_millis::optional")]
    pub last_output: Option<SystemTime>,
    /// When Nook last heard that an operation of the agent starts or has ended, in
    /// milliseconds since the epoch. It is `None` for an agent that has told of none, for a
    /// gate, and in a conversation, where the screen tells what the agent does.
    #[serde(rename = "last_operation_ms", with = "unix_millis::optional")]
    pub last_operation: Option<SystemTime>,
    /// Whether it is an agent that waits for the user: for the next message, an answer,
    /// or a permission. It is false if that cannot be known.
    pub waits_for_user: bool,
}

impl Activity {
    /// How long ago the last sign was, which is output or an operation, once that is long
    /// enough to say so. An agent that has given no sign at all may print only at its end,
    /// as some do, so its silence says nothing.
    #[must_use]
    pub fn quiet_for(&self, now: SystemTime) -> Option<Duration> {
        let last_sign = self.last_output.max(self.last_operation)?;
        let quiet = now.duration_since(last_sign).ok()?;
        (quiet >= QUIET_AFTER).then_some(quiet)
    }

    /// That of the step that writes to the last log in `logs`, the directory of one run,
    /// if that is the agent or a gate. `last_operation` is that of the agent.
    #[must_use]
    pub fn of_logs(logs: &Path, last_operation: Option<SystemTime>) -> Option<Self> {
        let LogFiles {
            step,
            stdout,
            stderr,
        } = task_log::existing(logs).pop()?;
        let printed = |path: &Path| {
            let metadata = path.metadata().ok().filter(|file| file.len() > 0)?;
            metadata.modified().ok()
        };
        (!matches!(step, Step::Setup | Step::Teardown)).then(|| Self {
            last_output: printed(&stdout).max(printed(&stderr)),
            last_operation: last_operation.filter(|_| step == Step::Agent),
            waits_for_user: false,
        })
    }
}

#[cfg(test)]
mod tests;
