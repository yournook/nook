//! What is recorded about the checks.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::OnFail;
use crate::event::{Event, millis};
use crate::exclusive::Holder;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task::TaskId;

/// The data of [`Event::CheckResult`]. A check finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// The name of the check.
    pub name: String,
    /// What it means for the task if the check did not pass.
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
    /// has none.
    pub config_commit: String,
    /// A hash of the environment the check ran with.
    pub env_hash: String,
    /// How long the check was allowed to take.
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
    /// The run in which the check ran, if this run took its result over instead
    /// of running it again, because it went on with more time for the checks that
    /// did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_from: Option<u32>,
    /// Whether the check could go on from files that it had left when it was stopped at its
    /// limit. It did not have to do all of its work then, so that it finished does not show that
    /// the limit is enough for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub went_on: bool,
}

impl CheckResult {
    /// Whether a signal ended the check, and not Nook at its limit.
    pub(crate) fn was_killed(&self) -> bool {
        self.outcome == CheckOutcome::Failed && self.exit_code.is_none()
    }

    /// How a person reads that the check did not finish: `did not finish in 45m`.
    /// `None` if it did.
    #[must_use]
    pub fn did_not_finish(&self) -> Option<String> {
        (self.outcome == CheckOutcome::TimedOut)
            .then(|| format!("did not finish in {}", crate::limit::show(self.timeout)))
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
/// when the turn goes to a third task. Any check can also wait because memory is short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckWaiting {
    /// The name of the check that waits.
    pub name: String,
    /// The position of the check, as in [`CheckStarted`].
    pub number: u32,
    /// How many checks the task has, as in [`CheckStarted`].
    pub total: u32,
    pub waits_for: WaitsFor,
}

/// What a check waits for before it starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WaitsFor {
    /// Memory, which is short, see [`crate::room`].
    Memory {
        /// Always true.
        memory: bool,
    },
    /// The task whose exclusive check runs.
    Task(OtherTask),
}

impl WaitsFor {
    pub const MEMORY: Self = Self::Memory { memory: true };
}

impl fmt::Display for WaitsFor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Memory { .. } => f.write_str("memory"),
            Self::Task(task) => task.fmt(f),
        }
    }
}

/// A task that another one waits for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherTask {
    /// Its project, or `None` if it is the one of the task that waits.
    pub project: Option<ProjectName>,
    /// Its ID, which only its project knows. `None` if it is no task but a
    /// [trial](crate::trial) of the gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
}

impl OtherTask {
    /// `holder` as a task or a trial of `project` sees it.
    pub(crate) fn seen_from(project: &ProjectName, (of, task): &Holder) -> Self {
        Self {
            project: (of != project).then(|| of.clone()),
            task: *task,
        }
    }
}

impl fmt::Display for OtherTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.task {
            Some(task) => write!(f, "task {task}")?,
            None => f.write_str("the trial of the gates")?,
        }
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

impl EventStore {
    /// Records which checks the run of a task is to have.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_checks_planned(
        &mut self,
        id: TaskId,
        planned: ChecksPlanned,
    ) -> Result<(), Error> {
        self.record(id, Event::ChecksPlanned(planned))
    }

    /// Records that a check is about to run.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_check_started(&mut self, id: TaskId, started: CheckStarted) -> Result<(), Error> {
        self.record(id, Event::CheckStarted(started))
    }

    /// Records that a check waits for that of another task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_check_waiting(&mut self, id: TaskId, waiting: CheckWaiting) -> Result<(), Error> {
        self.record(id, Event::CheckWaiting(waiting))
    }

    /// Records the result of a check.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_check(&mut self, id: TaskId, result: CheckResult) -> Result<(), Error> {
        self.record(id, Event::CheckResult(result))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::Duration;

    use super::{
        CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned, OtherTask,
        PlannedCheck, WaitsFor,
    };
    use crate::config::OnFail;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    pub(crate) fn sample_waiting(project: Option<&str>) -> CheckWaiting {
        CheckWaiting {
            name: "mutants".to_owned(),
            number: 2,
            total: 3,
            waits_for: WaitsFor::Task(OtherTask {
                project: project.map(|name| name.parse().unwrap()),
                task: TaskId::new(19),
            }),
        }
    }

    pub(crate) fn sample_result() -> CheckResult {
        CheckResult {
            name: "test".to_owned(),
            on_fail: OnFail::Fail,
            outcome: CheckOutcome::Failed,
            exit_code: Some(1),
            duration: Duration::from_millis(1234),
            commit: "c0ffee".to_owned(),
            config_commit: "c0f1".to_owned(),
            env_hash: "e1".to_owned(),
            timeout: Duration::from_secs(60),
            taken_from: Some(1),
            went_on: true,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(
                4,
                Event::CheckStarted(CheckStarted {
                    name: "test".to_owned(),
                    number: 1,
                    total: 2,
                }),
            ),
            sample_recorded(
                5,
                Event::ChecksPlanned(ChecksPlanned {
                    checks: vec![
                        PlannedCheck {
                            name: "test".to_owned(),
                            on_fail: OnFail::Fail,
                        },
                        PlannedCheck {
                            name: "mutants".to_owned(),
                            on_fail: OnFail::Review,
                        },
                    ],
                }),
            ),
            sample_recorded(6, Event::CheckWaiting(sample_waiting(None))),
            sample_recorded(7, Event::CheckWaiting(sample_waiting(Some("web")))),
            sample_recorded(8, Event::CheckResult(sample_result())),
            sample_recorded(
                9,
                Event::CheckWaiting(CheckWaiting {
                    waits_for: WaitsFor::Task(OtherTask {
                        project: None,
                        task: None,
                    }),
                    ..sample_waiting(None)
                }),
            ),
            sample_recorded(
                10,
                Event::CheckWaiting(CheckWaiting {
                    waits_for: WaitsFor::MEMORY,
                    ..sample_waiting(None)
                }),
            ),
        ]
    }
}
