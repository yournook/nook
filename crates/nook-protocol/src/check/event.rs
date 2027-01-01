use std::fmt;
use std::time::Duration;

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::config::OnFail;
use crate::event::millis;
use crate::exclusive::Holder;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The data of [`Event::CheckResult`](crate::event::Event::CheckResult).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub on_fail: OnFail,
    pub outcome: CheckOutcome,
    pub exit_code: Option<i32>,
    /// How long the check ran, to the millisecond.
    #[serde(rename = "duration_ms", with = "millis")]
    pub duration: Duration,
    pub commit: String,
    /// The commit that the `nook.toml` of the repository was read from, or that
    /// has none.
    pub config_commit: String,
    pub env_hash: String,
    #[serde(rename = "timeout_ms", with = "millis")]
    pub timeout: Duration,
    /// The run whose result this run took over, because it went on with more time for the checks
    /// that did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_from: Option<u32>,
    /// The check could go on from files that it had left when it was stopped at its limit. So that
    /// it finished does not show that the limit is enough for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub went_on: bool,
    /// The check passed although a test runner in it said that it ran no test. False if no runner
    /// that Nook knows said so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ran_no_test: bool,
}

impl CheckResult {
    /// Whether a signal ended the check, and not Nook at its limit.
    #[must_use]
    pub fn was_killed(&self) -> bool {
        self.outcome == CheckOutcome::Failed && self.exit_code.is_none()
    }

    /// Such as `did not finish in 45m`. `None` if the check did.
    #[must_use]
    pub fn did_not_finish(&self) -> Option<String> {
        (self.outcome == CheckOutcome::TimedOut).then(|| {
            say!(
                "did not finish in {time}",
                time = crate::limit::show(self.timeout)
            )
        })
    }
}

/// The data of [`Event::ChecksPlanned`](crate::event::Event::ChecksPlanned). Recorded once for a
/// run, before the first check starts or waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksPlanned {
    /// In the order in which they run.
    pub checks: Vec<PlannedCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedCheck {
    pub name: String,
    /// A check with [`OnFail::Review`] does not run if an earlier one fails the task.
    pub on_fail: OnFail,
}

/// The data of [`Event::CheckStarted`](crate::event::Event::CheckStarted). A check is about to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckStarted {
    pub name: String,
    /// The position among the checks of the task, from 1, in the order they run.
    pub number: u32,
    /// This includes the checks that do not run if an earlier one fails the task.
    pub total: u32,
}

/// The data of [`Event::CheckWaiting`](crate::event::Event::CheckWaiting). Its text is what the
/// user reads, such as `mutants waits for task 19`.
///
/// Recorded again when the turn goes to a third task. Any check can also wait because memory is
/// short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckWaiting {
    pub name: String,
    /// As in [`CheckStarted`].
    pub number: u32,
    /// As in [`CheckStarted`].
    pub total: u32,
    pub waits_for: WaitsFor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WaitsFor {
    /// See [`crate::room`].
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
            Self::Memory { .. } => f.write_str(say!("memory")),
            Self::Task(task) => task.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherTask {
    /// Its project, or `None` if it is the one of the task that waits.
    pub project: Option<ProjectName>,
    pub task: TaskId,
}

impl OtherTask {
    #[must_use]
    pub fn seen_from(project: &ProjectName, (of, task): &Holder) -> Self {
        Self {
            project: (of != project).then(|| of.clone()),
            task: *task,
        }
    }
}

impl fmt::Display for OtherTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = self.task;
        f.write_str(&match &self.project {
            Some(project) => say!("task {id} of {project}", id, project),
            None => say!("task {id}", id),
        })
    }
}

impl fmt::Display for CheckWaiting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (gate, other) = (&self.name, &self.waits_for);
        f.write_str(&say!("{gate} waits for {other}", gate, other))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Passed,
    Failed,
    TimedOut,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{
        CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned, OtherTask,
        PlannedCheck, WaitsFor,
    };
    use crate::config::OnFail;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;
    use std::time::Duration;

    #[must_use]
    pub fn sample_waiting(project: Option<&str>) -> CheckWaiting {
        CheckWaiting {
            name: "mutants".to_owned(),
            number: 2,
            total: 3,
            waits_for: WaitsFor::Task(OtherTask {
                project: project.map(|name| name.parse().unwrap()),
                task: TaskId::new(19).unwrap(),
            }),
        }
    }

    #[must_use]
    pub fn sample_result() -> CheckResult {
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
            ran_no_test: true,
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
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
                    waits_for: WaitsFor::MEMORY,
                    ..sample_waiting(None)
                }),
            ),
        ]
    }
}
