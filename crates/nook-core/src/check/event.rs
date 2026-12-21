//! What is recorded about the checks.

use std::fmt;
use std::time::Duration;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::OnFail;
use crate::event::{Event, millis};
use crate::project::ProjectName;
#[cfg(doc)]
use crate::store::StoreError;
use crate::store::{EventStore, to_json};
#[cfg(doc)]
use crate::task::TaskError;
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

/// Says which check of task `id` runs or waits now, if one does.
pub(crate) fn set_check(
    conn: &Connection,
    id: TaskId,
    running: Option<&CheckStarted>,
    waiting: Option<&CheckWaiting>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE tasks SET running_check = ?2, waiting_check = ?3 WHERE id = ?1",
        params![
            id,
            running.map(to_json).transpose()?,
            waiting.map(to_json).transpose()?,
        ],
    )?;
    Ok(())
}

impl EventStore {
    /// Records which checks the run of a task is to have.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_checks_planned(
        &mut self,
        id: TaskId,
        planned: ChecksPlanned,
    ) -> Result<(), Error> {
        self.record(id, &Event::ChecksPlanned(planned))
    }

    /// Records that a check is about to run.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_check_started(&mut self, id: TaskId, started: CheckStarted) -> Result<(), Error> {
        self.record(id, &Event::CheckStarted(started))
    }

    /// Records that a check waits for that of another task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_check_waiting(&mut self, id: TaskId, waiting: CheckWaiting) -> Result<(), Error> {
        self.record(id, &Event::CheckWaiting(waiting))
    }

    /// Records the result of a check.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_check(&mut self, id: TaskId, result: CheckResult) -> Result<(), Error> {
        self.record(id, &Event::CheckResult(result))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::Duration;

    use super::{
        CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned, OtherTask,
        PlannedCheck,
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
            waits_for: OtherTask {
                project: project.map(|name| name.parse().unwrap()),
                task: TaskId::new(19).unwrap(),
            },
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
            timeout: Some(Duration::from_secs(60)),
            taken_from: Some(1),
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
        ]
    }
}

#[cfg(test)]
mod tests {
    use crate::config::OnFail;
    use crate::event::Event;
    use crate::store::fixture::{Fixture, created};

    #[test]
    fn a_check_result_of_an_older_nook_is_read() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let data = serde_json::json!({
            "name": "test",
            "outcome": "passed",
            "exit_code": 0,
            "duration_ms": 1234,
            "commit": "c0ffee",
            "base_commit": "ba5e",
            "env_hash": "e1",
        });
        store
            .conn()
            .execute(
                "INSERT INTO events (task_id, kind, data, recorded_at)
                 VALUES (?1, 'check_result', ?2, 0)",
                (1, data.to_string()),
            )
            .unwrap();

        let events = store.events(id).unwrap();

        let Event::CheckResult(result) = &events[1].event else {
            panic!("expected a check result, got {:?}", events[1].event);
        };
        assert_eq!(result.config_commit, "ba5e");
        assert_eq!(result.on_fail, OnFail::Fail);
    }
}
