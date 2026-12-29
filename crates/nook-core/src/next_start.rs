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
use crate::limit_wait::NoResume;
use crate::retry::auto::AutoRetryReport;
use crate::retry_stop::RetryStop;
use crate::task::Task;

/// The next start of a task that Nook has planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NextStart {
    /// When it starts, or begins to wait for a slot. It can be over, for example while the
    /// project is stopped.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// Why.
    pub why: StartReason,
}

/// Why Nook starts a task by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartReason {
    /// It failed, and its `[retry]` allows another run.
    AutoRetry,
    /// Its agent stopped at a limit of its plan, and that is over then.
    LimitOver,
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
    /// Why it does not resume the task by itself, if the agent stopped at a limit of its plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_resume: Option<NoResume>,
    /// Why it let the task wait for its start, if it did so by itself and the task still waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_by: Option<StartReason>,
    /// Why the automatic retry that comes next does not start, if those of the project are
    /// stopped. The other fields are then as if they were not. It comes from the other tasks, so
    /// it is [added](crate::scheduler::Scheduler::tell_why_now) to each answer of the daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_stop: Option<RetryStop>,
}

impl StartReport {
    pub(crate) fn of(task: &Task) -> Self {
        Self {
            auto_retries: task.retries.report(),
            next_start: task.next_start(),
            start_failed: task.start_failed.clone(),
            no_resume: task.no_resume(),
            queued_by: task.queued_by(),
            retry_stop: None,
        }
    }
}

impl StartReason {
    /// What starts, for a person.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::AutoRetry => "retry",
            Self::LimitOver => "resume",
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
    ///
    /// There is none after a rule about the closed pull request asked for a drop that was refused: a
    /// person has to decide then, and the worktree may be half gone. There is none either while the
    /// branch has commits from after the run, because a person works on the task.
    pub(crate) fn planned_start(&self) -> Option<NextStart> {
        let is_put_off = { self.by_hand.as_ref() }.is_some_and(|found| found.after_run);
        self.start_without_commits().filter(|_| !is_put_off)
    }

    /// Like [`planned_start`](Self::planned_start), but also while new commits put the start off. It
    /// is planned again once they are gone.
    pub(crate) fn start_without_commits(&self) -> Option<NextStart> {
        if { self.closing.as_ref() }.is_some_and(|closing| closing.was_refused()) {
            return None;
        }
        // A task stops because of a limit or because of something that its agent could fix, so there
        // is never more than one of them.
        let resume = { self.limit_wait.next() }.filter(|_| !self.retries.changed_settings());
        self.retries.next(self.state_since).or(resume)
    }

    /// Whether Nook began the last run of the task by itself, and no person has taken that over, or
    /// whether a lead began the one that has not ended yet.
    pub(crate) fn is_begun_by_nook(&self) -> bool {
        self.retries.began_last() || self.limit_wait.began_by_itself() || self.retries.by_lead()
    }

    /// Why Nook let the task wait for its start, if it did so by itself and the task still waits.
    pub(crate) fn queued_by(&self) -> Option<StartReason> {
        if !self.state.is_pending() {
            None
        } else if self.retries.began_last() {
            Some(StartReason::AutoRetry)
        } else {
            self.limit_wait
                .began_last()
                .then_some(StartReason::LimitOver)
        }
    }

    /// Why Nook does not resume the task by itself, if its agent stopped at a limit of its plan and
    /// that is so.
    #[must_use]
    pub fn no_resume(&self) -> Option<NoResume> {
        let changed = self.limit_wait.next().is_some() && self.retries.changed_settings();
        let changed = changed.then_some(NoResume::SettingsChanged);
        self.limit_wait.never().or(changed)
    }
}
