//! When and why Nook starts a task that has ended again by itself.
//!
//! This is the one place that says so. Another reason is a variant of [`StartReason`], a line in
//! `Task::planned_start`, and an arm in `scheduler/next_start.rs`. It has to follow from the events
//! of the task, so that it is the same after a restart of the daemon.

use std::time::SystemTime;

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::config::Failure;
use crate::event::{StartFailed, unix_millis};
use crate::limit_wait::NoResume;
use crate::retry::auto::AutoRetryReport;
use crate::task::Task;

pub mod event;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NextStart {
    /// When it starts, or begins to wait for a slot. It can be over, for example while the
    /// project is stopped.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    pub why: StartReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartReason {
    AutoRetry,
    /// This is a limit of the plan of its agent.
    LimitOver,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartReport {
    /// This is `None` if the settings of the task turn that off.
    pub auto_retries: Option<AutoRetryReport>,
    pub next_start: Option<NextStart>,
    /// The start was due and failed. Nook keeps trying.
    pub start_failed: Option<StartFailed>,
    /// This is there if the agent stopped at a limit of its plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_resume: Option<NoResume>,
    /// This is there if Nook let it wait by itself and the task still waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_by: Option<StartReason>,
}

impl StartReport {
    pub(crate) fn of(task: &Task) -> Self {
        Self {
            auto_retries: task.retries.report(),
            next_start: task.next_start(),
            start_failed: task.start_failed.clone(),
            no_resume: task.no_resume(),
            queued_by: task.queued_by(),
        }
    }
}

impl StartReason {
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::AutoRetry => say!("retry"),
            Self::LimitOver => say!("resume"),
        }
    }
}

impl Task {
    /// Only if that needs nobody. Every change of the state of the task decides it anew.
    #[must_use]
    pub fn next_start(&self) -> Option<NextStart> {
        self.planned_start().filter(|_| self.start_failed.is_none())
    }

    /// Like [`next_start`](Self::next_start), but also if the start was due and failed. Nook keeps
    /// trying, because the reason can go away, such as a mistake in a `nook.toml`.
    ///
    /// There is none once the pull request was closed, until a person decides, and none after a run
    /// that only brought the base branch in. There is also none while the branch has commits from
    /// after the run, because a person works on the task.
    #[must_use]
    pub fn planned_start(&self) -> Option<NextStart> {
        self.start_without_commits()
            .filter(|_| !self.is_put_off_by_commits())
    }

    /// Whether an automatic retry would be [planned](Self::planned_start) if the task stopped now
    /// with this `failure`, and no gate had failed.
    #[must_use]
    pub fn would_be_retried(&self, failure: Failure) -> bool {
        let needs_person = self.leaves_start_to_person() || self.is_put_off_by_commits();
        !needs_person && self.retries.would_follow(failure)
    }

    /// What fails after Nook alone brought the base branch in can be a fault of that branch, which no
    /// agent has to work around.
    fn leaves_start_to_person(&self) -> bool {
        self.closed_undecided || self.has_base_as_commit()
    }

    fn is_put_off_by_commits(&self) -> bool {
        { self.by_hand.as_ref() }.is_some_and(|found| found.after_run)
    }

    /// Like [`planned_start`](Self::planned_start), but also while new commits put the start off.
    pub(crate) fn start_without_commits(&self) -> Option<NextStart> {
        if self.leaves_start_to_person() {
            return None;
        }
        // A task stops because of a limit or because of something that its agent could fix, so there
        // is never more than one of them.
        let resume = { self.limit_wait.next() }.filter(|_| !self.retries.changed_settings());
        self.retries.next(self.state_since).or(resume)
    }

    #[must_use]
    pub fn is_begun_by_nook(&self) -> bool {
        self.retries.began_last() || self.limit_wait.began_last()
    }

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

    #[must_use]
    pub fn no_resume(&self) -> Option<NoResume> {
        let changed = self.limit_wait.next().is_some() && self.retries.changed_settings();
        let changed = changed.then_some(NoResume::SettingsChanged);
        self.limit_wait.never().or(changed)
    }
}
