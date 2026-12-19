//! What `nook status` tells about a task.
//!
//! The types here are part of the wire format of [`crate::protocol`], and
//! `nook status --json` prints them as they are. `docs/status-json.md`
//! describes that output, so a change here has to update it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{CheckResult, DiffSummary, Event, Signal};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;

/// A task in short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReport {
    /// The ID of the task.
    pub id: TaskId,
    /// The branch of the task.
    pub branch: String,
    /// The state of the task.
    pub state: TaskState,
    /// Why the task is in that state.
    pub reason: String,
}

impl From<Task> for TaskReport {
    fn from(task: Task) -> Self {
        Self {
            id: task.id,
            branch: task.branch,
            state: task.state,
            reason: task.reason,
        }
    }
}

/// A task with everything that was recorded about its result so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetails {
    /// The task in short.
    #[serde(flatten)]
    pub task: TaskReport,
    /// The worktree directory. It exists only while the task has a worktree.
    pub worktree: PathBuf,
    /// The name of the agent in `nook.toml`, or `None` for a task older than
    /// this field.
    pub agent: Option<String>,
    /// What the user wrote, or `None` for a task older than this field.
    pub prompt: Option<String>,
    /// The whole text that the agent got, once it was started.
    pub agent_prompt: Option<String>,
    /// The commit to verify, once the agent has ended.
    pub commit: Option<String>,
    /// The checks that have ended, in the order they ran.
    pub checks: Vec<CheckReport>,
    /// Why a person has to look at the task although every check passed, in
    /// order. They stay when the person has decided.
    pub signals: Vec<Signal>,
    /// The changes against the base, once the agent has ended.
    pub diff: Option<DiffSummary>,
    /// The logs that exist, in the order the steps ran.
    pub logs: Vec<StepLog>,
}

/// A check that has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    /// The step of the check, which its [`StepLog`] has too.
    pub step: String,
    /// The recorded result.
    #[serde(flatten)]
    pub result: CheckResult,
}

/// Where the output of one step of a task is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLog {
    /// `setup`, `agent`, or `check-<number>`.
    pub step: String,
    /// The file that holds the standard output.
    pub stdout: PathBuf,
    /// The file that holds the standard error.
    pub stderr: PathBuf,
}

/// Reads the details of task `id`, whose log directory is `logs`.
///
/// # Errors
///
/// Returns [`Error::TaskNotFound`] if there is no such task, and the errors of
/// [`EventStore::events`].
pub(crate) fn details(store: &EventStore, logs: &Path, id: TaskId) -> Result<TaskDetails, Error> {
    // Read before the events, so that a task that ends meanwhile is never
    // reported as ended without its last results.
    let task = store.task(id)?;
    let (mut agent, mut prompt, mut agent_prompt) = (None, None, None);
    let mut commit = None;
    let mut diff = None;
    let mut checks = Vec::new();
    let mut signals = Vec::new();
    for recorded in store.events(id)? {
        match recorded.event {
            Event::CommitRecorded(recorded) => commit = Some(recorded.commit),
            Event::DiffSummaryRecorded(summary) => diff = Some(summary),
            Event::CheckResult(result) => checks.push(CheckReport {
                step: task_log::check_step(checks.len() + 1),
                result,
            }),
            Event::SignalsFound(found) => signals = found.signals,
            Event::TaskCreated(created) => (agent, prompt) = (created.agent, created.prompt),
            Event::AgentPrompted(prompted) => {
                agent = Some(prompted.agent);
                agent_prompt = Some(prompted.prompt);
            }
            Event::StateChanged(_)
            | Event::CheckStarted(_)
            | Event::ProcessGroupStarted(_)
            | Event::WorktreePrepared(_)
            | Event::RefsChanged(_) => {}
        }
    }
    Ok(TaskDetails {
        worktree: task.worktree.clone(),
        task: task.into(),
        agent,
        prompt,
        agent_prompt,
        commit,
        checks,
        signals,
        diff,
        logs: task_log::existing(logs),
    })
}
