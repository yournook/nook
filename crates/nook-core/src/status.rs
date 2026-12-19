//! What `nook status` tells about a task.
//!
//! The types here are part of the wire format of [`crate::protocol`], and
//! `nook status --json` prints them as they are. `docs/status-json.md`
//! describes that output, so a change here has to update it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{CheckResult, Decision, DiffSummary, Event, Risk, Signal};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log::{self, LogFiles, Step};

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
    /// The name of the agent, or `None` for a task older than
    /// this field.
    pub agent: Option<String>,
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// What the user wrote, or `None` for a task older than this field and for an
    /// interactive one that was started without a prompt.
    pub prompt: Option<String>,
    /// The whole text that the agent got, once it was started with one.
    pub agent_prompt: Option<String>,
    /// The commit to verify, once the agent has ended.
    pub commit: Option<String>,
    /// The checks that have ended, in the order they ran.
    pub checks: Vec<CheckReport>,
    /// The risk of the changes, once every check has ended and none failed the
    /// task. `None` for a task that was checked before this field.
    pub risk: Option<Risk>,
    /// Why a person has to look at the task although no check failed, in
    /// order. They stay when the person has decided.
    pub signals: Vec<Signal>,
    /// What a person decided about the task, if they did.
    pub decision: Option<Decision>,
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
    /// What a person calls the step: the name of the check, or the same as
    /// `step` for setup, the agent, and a check whose name was not recorded.
    pub name: String,
    /// Whether the step has ended, so that its files no longer change.
    pub ended: bool,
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
    let mut interactive = false;
    let mut commit = None;
    let mut diff = None;
    let mut checks: Vec<CheckReport> = Vec::new();
    let mut running_check = None;
    let mut risk = None;
    let mut signals = Vec::new();
    let mut decision = None;
    for recorded in store.events(id)? {
        match recorded.event {
            Event::CommitRecorded(recorded) => commit = Some(recorded.commit),
            Event::DiffSummaryRecorded(summary) => diff = Some(summary),
            Event::CheckStarted(started) => running_check = Some(started.name),
            Event::CheckResult(result) => {
                running_check = None;
                checks.push(CheckReport {
                    step: task_log::check_step(checks.len() + 1),
                    result,
                });
            }
            Event::RiskJudged(judged) => risk = Some(judged),
            Event::SignalsFound(found) => signals = found.signals,
            Event::TaskCreated(created) => {
                (agent, prompt) = (created.agent, created.prompt);
                interactive = created.interactive;
            }
            Event::AgentPrompted(prompted) => {
                agent = Some(prompted.agent);
                agent_prompt = Some(prompted.prompt);
            }
            Event::StateChanged(change) => decision = change.decision.or(decision),
            Event::ProcessGroupStarted(_)
            | Event::WorktreePrepared(_)
            | Event::RefsChanged(_)
            | Event::ConfigRecorded(_) => {}
        }
    }
    let logs = task_log::existing(logs)
        .into_iter()
        .map(|files| step_log(files, task.state, &checks, running_check.as_deref()))
        .collect();
    Ok(TaskDetails {
        worktree: task.worktree.clone(),
        task: task.into(),
        agent,
        interactive,
        prompt,
        agent_prompt,
        commit,
        checks,
        risk,
        signals,
        decision,
        diff,
        logs,
    })
}

/// Describes the log `files` of a step. `checks` are the ones that have ended,
/// and `running_check` is the name of the one that was started after them.
fn step_log(
    files: LogFiles,
    state: TaskState,
    checks: &[CheckReport],
    running_check: Option<&str>,
) -> StepLog {
    use TaskState::{Preparing, Queued, Running, Verifying};

    let LogFiles {
        step,
        stdout,
        stderr,
    } = files;
    // A log can be newer than `state`, so a step has ended only if the task is
    // past it, not merely somewhere else.
    let (name, ended) = match step {
        Step::Setup => (None, !matches!(state, Queued | Preparing)),
        Step::Agent => (None, !matches!(state, Queued | Preparing | Running)),
        Step::Check(number) => {
            let ended = checks.get(number - 1).map(|check| &*check.result.name);
            let is_next = number == checks.len() + 1;
            (
                ended.or(running_check.filter(|_| is_next)),
                ended.is_some() || !matches!(state, Queued | Preparing | Running | Verifying),
            )
        }
    };
    let step = step.id();
    StepLog {
        name: name.map_or_else(|| step.clone(), str::to_owned),
        ended,
        step,
        stdout,
        stderr,
    }
}
