//! Stopping the automatic retries of a project after several of them failed in a row, until a
//! person allows them again.
//!
//! Something outside of the tasks may be broken then, such as a service that every check needs, and
//! each task would use up its retries for nothing. The project itself goes on.
//!
//! The count follows from the events of the project alone. The change that ends a run says how it
//! ended ([`RunEnd`]), so a daemon that is killed at any moment neither forgets a failure nor
//! counts one twice. An end that does not say it, such as every one that an older nook recorded,
//! does not count. While the retries are stopped, the event store refuses to begin one, and leaves
//! one that waits already in the queue. One that runs goes on to its end.

pub(crate) mod event;
pub(crate) mod resume;
pub(crate) mod with_daemon;

use std::fmt;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::{Event, RecordedEvent, unix_millis};
use crate::next_start::StartReason;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

/// How many automatic retries in a row have to fail.
pub const FAILURES_IN_A_ROW: u32 = 5;

/// How to allow them again, as the end of a sentence about the stop.
pub const HOW_TO_ALLOW: &str = "`nook project allow-retries` allows them again";

/// That the automatic retries of a project are stopped, and why. As text, it is one sentence
/// without its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryStop {
    /// The task whose automatic retry failed last.
    pub task: TaskId,
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
}

impl fmt::Display for RetryStop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "nook stopped the automatic retries: {FAILURES_IN_A_ROW} failed in a row, the last \
             one in task {}",
            self.task
        )
    }
}

/// How a run ended, if that can say something about what is outside of its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunEnd {
    Passed,
    Failed,
}

impl RunEnd {
    /// How a run ends with `trigger`. One that a person or a killed daemon stopped says nothing,
    /// nor does one whose result a person has to look at.
    pub(crate) fn of(trigger: Trigger) -> Option<Self> {
        match trigger {
            Trigger::ChecksPassed => Some(Self::Passed),
            Trigger::PreparationFailed
            | Trigger::AgentFailed
            | Trigger::AgentTimedOut
            | Trigger::CommitFailed
            | Trigger::CheckFailed
            | Trigger::CheckNotStarted => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The automatic retries of a project that failed since one passed or a person allowed them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Streak {
    failed: u32,
    /// Since the last of them, if they were enough. Only a person takes it away.
    stop: Option<RetryStop>,
}

impl Streak {
    pub(crate) fn stop(&self) -> Option<RetryStop> {
        self.stop
    }

    /// Takes in the next event of the project. `task` is its task as it was before that.
    pub(crate) fn take(&mut self, task: Option<&Task>, recorded: &RecordedEvent) {
        let end = match &recorded.event {
            Event::RetriesAllowed(_) => {
                *self = Self::default();
                return;
            }
            Event::StateChanged(change) => change.run_end,
            _ => None,
        };
        let is_auto_retry = task.is_some_and(|task| {
            // Whatever else went wrong, a person has to look at the settings.
            task.retries.began_last() && !task.retries.changed_settings()
        });
        if !is_auto_retry || self.stop.is_some() {
            return;
        }
        match end {
            Some(RunEnd::Passed) => self.failed = 0,
            Some(RunEnd::Failed) => {
                self.failed += 1;
                self.stop = (self.failed == FAILURES_IN_A_ROW).then_some(RetryStop {
                    task: recorded.task,
                    at: recorded.recorded_at,
                });
            }
            None => {}
        }
    }
}

impl Task {
    /// Whether it starts next as an automatic retry, now or later. It does not while those of the
    /// project are stopped.
    #[must_use]
    pub fn awaits_auto_retry(&self) -> bool {
        let next = self.planned_start().map(|next| next.why);
        next.or(self.queued_by()) == Some(StartReason::AutoRetry)
    }
}

#[cfg(test)]
mod tests;
