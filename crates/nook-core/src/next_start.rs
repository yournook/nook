//! When and why Nook starts a task that has ended again by itself.
//!
//! This is the one place that says so, for the daemon that starts it and for everyone who shows
//! it. Another reason is a variant of [`StartReason`], a line in `Task::planned_start`, and an arm
//! in `scheduler/next_start.rs`, which starts the task. It has to follow from the events of the
//! task, so that it is the same after a restart of the daemon.

pub(crate) mod event;

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::{StartFailed, unix_millis};
use crate::retry::auto::AutoRetryReport;
use crate::task::Task;

/// The next start of a task that Nook has planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStart {
    /// When it starts, or begins to wait for a slot. It can be over, for example while the
    /// project is stopped.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// Why.
    pub why: StartReason,
}

/// Why Nook starts a task by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartReason {
    /// It failed, and its `[retry]` allows another run.
    AutoRetry,
}

/// What Nook did and will do to start a task again by itself, for a person.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartReport {
    /// How often it retried the task, or `None` if the settings of the task turn that off.
    pub auto_retries: Option<AutoRetryReport>,
    /// When and why it starts the task next, if that needs nobody.
    pub next_start: Option<NextStart>,
    /// Why it did not start the task when that was due, if it tried and failed. It keeps
    /// trying.
    pub start_failed: Option<StartFailed>,
}

impl StartReport {
    pub(crate) fn of(task: &Task) -> Self {
        Self {
            auto_retries: task.retries.report(),
            next_start: task.next_start(),
            start_failed: task.start_failed.clone(),
        }
    }
}

impl StartReason {
    /// What starts, for a person.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::AutoRetry => "retry",
        }
    }
}

impl Task {
    /// When and why Nook starts the task next, if that needs nobody. Every change of its state
    /// decides that anew.
    #[must_use]
    pub fn next_start(&self) -> Option<NextStart> {
        self.planned_start().filter(|_| self.start_failed.is_none())
    }

    /// Like [`next_start`](Self::next_start), but also if the start was due and failed. Nook
    /// keeps trying, because the reason can go away, such as a mistake in a `nook.toml`.
    pub(crate) fn planned_start(&self) -> Option<NextStart> {
        self.retries.next(self.state_since)
    }
}
