//! What is recorded about the checks.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::OnFail;
#[cfg(doc)]
use crate::event::Event;
use crate::event::millis;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The data of [`Event::CheckResult`]. A check finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// The name of the check.
    pub name: String,
    /// What it means for the task if the check did not pass. Events older than
    /// this field have only checks that fail the task.
    #[serde(default)]
    pub on_fail: OnFail,
    /// How the check ended.
    pub outcome: CheckOutcome,
    /// The exit code, if the check exited on its own.
    pub exit_code: Option<i32>,
    /// How long the check ran, to the millisecond.
    #[serde(rename = "duration_ms", with = "millis")]
    pub duration: Duration,
    /// The commit the check ran against.
    pub commit: String,
    /// The commit that the `nook.toml` of the repository was read from, or that
    /// has none. Older events call it `base_commit`.
    #[serde(alias = "base_commit")]
    pub config_commit: String,
    /// A hash of the environment the check ran with.
    pub env_hash: String,
    /// How long the check was allowed to take. `None` in events older than this field.
    #[serde(
        default,
        rename = "timeout_ms",
        with = "millis::optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub timeout: Option<Duration>,
    /// The run in which the check ran, if this run took its result over instead
    /// of running it again, because it went on with more time for the checks that
    /// did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_from: Option<u32>,
}

impl CheckResult {
    /// How a person reads that the check did not finish: `did not finish in 45m`.
    /// `None` if it did, or if its limit was not recorded.
    #[must_use]
    pub fn did_not_finish(&self) -> Option<String> {
        let limit = self
            .timeout
            .filter(|_| self.outcome == CheckOutcome::TimedOut)?;
        Some(format!("did not finish in {}", crate::limit::show(limit)))
    }
}

/// The data of [`Event::ChecksPlanned`]. The checks of a run are about to begin. Recorded
/// once for a run, before the first of them starts or waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksPlanned {
    /// Every check of the configuration of the run, in the order they run.
    pub checks: Vec<PlannedCheck>,
}

/// A check that a run is to have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedCheck {
    /// The name of the check.
    pub name: String,
    /// What it means for the task if the check does not pass. One with
    /// [`OnFail::Review`] does not run if an earlier one fails the task.
    pub on_fail: OnFail,
}

/// The data of [`Event::CheckStarted`]. A check is about to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckStarted {
    /// The name of the check.
    pub name: String,
    /// The position of the check among the checks of the task, from 1, in the
    /// order they run.
    pub number: u32,
    /// How many checks the task has, with those that do not run if an earlier
    /// one fails the task.
    pub total: u32,
}

/// The data of [`Event::CheckWaiting`]. Its text is what the user reads, such as
/// `mutants waits for task 19`.
///
/// An exclusive check cannot start yet, because that of another task runs. Recorded again
/// when the turn goes to a third task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckWaiting {
    /// The name of the check that waits.
    pub name: String,
    /// The position of the check, as in [`CheckStarted`].
    pub number: u32,
    /// How many checks the task has, as in [`CheckStarted`].
    pub total: u32,
    /// The task whose exclusive check runs.
    pub waits_for: OtherTask,
}

/// A task that another one waits for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherTask {
    /// Its project, or `None` if it is the one of the task that waits.
    pub project: Option<ProjectName>,
    /// Its ID, which only its project knows.
    pub task: TaskId,
}

impl fmt::Display for OtherTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "task {}", self.task)?;
        match &self.project {
            Some(project) => write!(f, " of {project}"),
            None => Ok(()),
        }
    }
}

impl fmt::Display for CheckWaiting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} waits for {}", self.name, self.waits_for)
    }
}

/// How a check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    /// The check exited with code 0.
    Passed,
    /// The check exited with another code or was killed by a signal.
    Failed,
    /// The check ran longer than its timeout.
    TimedOut,
}
