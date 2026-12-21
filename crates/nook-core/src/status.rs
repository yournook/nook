//! What `nook status` tells about a task.
//!
//! The types here are part of the wire format of [`crate::protocol`], and
//! `nook status --json` prints them as they are. `docs/status-json.md`
//! describes that output, so a change here has to update it.

pub(crate) mod protocol;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::activity::Activity;
use crate::config::OnFail;
use crate::event::{
    AgentNote, CheckOutcome, CheckResult, CheckWaiting, Decision, DiffSummary, Event, NoteIssue,
    PlannedCheck, PullRequest, PushFailed, RecordedEvent, Risk, Signal, current_run,
};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::{self, GateLimit};
use crate::note::{self, LastMessage};
use crate::pattern::PathPattern;
use crate::pull_request::{self, Problem, PullRequestStatus, PullRequestUnreachable, Readiness};
use crate::recheck;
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
    /// The check of a Verifying task that waits for that of another task, if one does.
    pub waiting_check: Option<Box<CheckWaiting>>,
    /// What the agent or the check that runs is doing, or `None` if none runs. Only the
    /// daemon that runs it knows, so it is no part of a [`Task`].
    pub activity: Option<Activity>,
}

impl TaskReport {
    /// Takes in what the agent or the check that runs is doing. `check_runs` is whether a
    /// check of the task runs. A task in which nothing runs has no activity, also if it
    /// ended after somebody looked.
    pub(crate) fn tell(&mut self, activity: Option<Activity>, check_runs: bool) {
        let runs = self.state == TaskState::Running || check_runs;
        self.activity = activity.filter(|_| runs);
    }

    /// Whether the agent waits for the user, so that the task needs them although it
    /// has not ended.
    #[must_use]
    pub fn waits_for_user(&self) -> bool {
        self.activity
            .is_some_and(|activity| activity.waits_for_user)
    }

    /// How long the agent or the check that runs has printed nothing, once that is long
    /// enough to say so.
    #[must_use]
    pub fn quiet_for(&self, now: SystemTime) -> Option<Duration> {
        self.activity?.quiet_for(now)
    }
}

impl From<Task> for TaskReport {
    fn from(task: Task) -> Self {
        Self {
            id: task.id,
            branch: task.branch,
            state: task.state,
            reason: task.reason,
            waiting_check: task.waiting_check,
            activity: None,
        }
    }
}

/// A task with everything that was recorded about its result so far. The answer to
/// [`Request::ShowTask`](crate::protocol::Request::ShowTask).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetails {
    /// The task in short.
    #[serde(flatten)]
    pub task: TaskReport,
    /// The worktree directory. It exists only while the task has a worktree.
    pub worktree: PathBuf,
    /// The name of the agent of its last run, or `None` for a task older than
    /// this field.
    pub agent: Option<String>,
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// What the user wrote for the last run of the agent, or `None` for a task
    /// older than this field and for an interactive run without a prompt.
    pub prompt: Option<String>,
    /// The issue on GitHub that the user started the task from, with its text as they
    /// read it then.
    pub issue: Option<Issue>,
    /// The files that the user expects the task to change, or empty if the user
    /// gave no scope.
    pub scope: Vec<PathPattern>,
    /// The whole text that the agent got in its last run, once it was started with
    /// one.
    pub agent_prompt: Option<String>,
    /// Every run of the agent, in order. A recheck has none. The fields above are
    /// those of the last one.
    pub agent_runs: Vec<AgentReport>,
    /// The commit to verify, once the agent has ended. A retry starts without one.
    pub commit: Option<String>,
    /// How many runs the task has had, counting the one that runs or is queued: 1,
    /// and one more for each recheck, each retry, and each conversation, also if nothing
    /// happened in it. It is the [`current_run`], which the board shows too.
    pub runs: u32,
    /// The run that the state is from, if every later one was a conversation in which
    /// nothing happened. The task is then as it was after this run.
    pub back_in_run: Option<u32>,
    /// The run that the state is from, if the agent of every later one changed nothing: it
    /// had a conversation or was to fix something. `nook status --json` does not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_in_run: Option<u32>,
    /// The checks that have ended in every run, in the order they ran.
    pub checks: Vec<CheckReport>,
    /// The checks without a result in every run, in the order they run, which is after
    /// `checks`. A run that began before Nook recorded the names of its checks has none.
    pub unfinished_checks: Vec<UnfinishedCheck>,
    /// The limits that the user gave gates of the task when they did not finish, the
    /// last one for each gate. They apply to the runs since, instead of those of the
    /// `nook.toml`.
    pub limits: Vec<GateLimit>,
    /// The risk of the changes, once every check of the last run has ended and
    /// none failed the task. `None` for a task that was checked before this field.
    pub risk: Option<Risk>,
    /// Why a person has to look at the task although no check failed, in
    /// order, as found in the last run. They stay when the person has decided.
    pub signals: Vec<Signal>,
    /// What a person decided about the task, if they did. A retry starts without a
    /// decision.
    pub decision: Option<Decision>,
    /// The changes of all runs against the base, once the agent has ended. A retry
    /// starts without them.
    pub diff: Option<DiffSummary>,
    /// The pull request that Nook opened for the task, if it did. It stays when the
    /// task runs again.
    pub pull_request: Option<PullRequest>,
    /// What GitHub said about the pull request last, if it was asked already.
    pub pull_request_status: Option<PullRequestStatus>,
    /// Why that is old, if GitHub does not answer anymore.
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// Why Nook did not push the commit on its own, if it tried and failed.
    pub push_failed: Option<PushFailed>,
    /// The logs that exist in every run, in the order the steps ran.
    pub logs: Vec<StepLog>,
}

impl TaskDetails {
    /// Why the pull request of the task needs the user, with the most important reason
    /// first.
    #[must_use]
    pub fn pull_request_problems(&self) -> Vec<Problem<'_>> {
        pull_request::problems(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// Whether the pull request of the task can be merged now, and if not, why.
    #[must_use]
    pub fn pull_request_readiness(&self) -> Readiness<'_> {
        pull_request::readiness(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// What the user has to know about the commits of the pull request that Nook did not
    /// push, if it has some.
    #[must_use]
    pub fn about_other_commits(&self) -> Option<&'static str> {
        pull_request::about_other_commits(
            &self.pull_request_readiness(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    /// The run whose gates say what the state of the task is: the last one, or an earlier
    /// one if the task is as it was because a conversation or a fix changed nothing.
    #[must_use]
    pub fn checked_run(&self) -> u32 {
        self.settled_in_run.unwrap_or(self.runs)
    }

    /// The limit that the user gave the check of `result`, if it ran with one.
    #[must_use]
    pub fn given_limit(&self, result: &CheckResult) -> Option<Duration> {
        let given = self.limits.iter().find(|limit| limit.name == result.name)?;
        result.timeout.filter(|timeout| *timeout == given.timeout)
    }

    /// The checks of the run that decides the state of the task that did not finish
    /// within their limit, each with the limit that Nook suggests for going on. They
    /// are what the user can give more time, if the task can be checked again.
    #[must_use]
    pub fn did_not_finish(&self) -> Vec<GateLimit> {
        let run = self.checked_run();
        let checks = self.checks.iter().filter(|check| check.run == run);
        let timed_out = checks.filter(|check| check.result.outcome == CheckOutcome::TimedOut);
        timed_out
            .filter_map(|check| {
                Some(GateLimit {
                    name: check.result.name.clone(),
                    timeout: limit::suggested(check.result.timeout?),
                })
            })
            .collect()
    }
}

/// One run of the agent, which may still be waiting to start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReport {
    /// The run of the task, counted from 1.
    pub run: u32,
    /// The name of the agent, or `None` for a task older than this field.
    pub agent: Option<String>,
    /// What the user wrote, or `None` for a task older than this field and for an
    /// interactive run without a prompt.
    pub prompt: Option<String>,
    /// The whole text that the agent got, once it was started with one.
    pub agent_prompt: Option<String>,
    /// What the agent was to fix, if the user let it fix something. The prompt is then the
    /// one that they confirmed.
    pub fix: Vec<Fault>,
    /// What the agent printed last, read from its log once it has ended. `None` for a
    /// conversation, if it printed nothing, and if its log is gone.
    pub last_message: Option<LastMessage>,
    /// The note that the agent left for the user in that message, if it did.
    pub note: Option<AgentNote>,
    /// The issue that the user opened on GitHub from the note, if they did.
    pub issue: Option<NoteIssue>,
}

impl AgentReport {
    /// A run whose agent has not started.
    fn new(run: u32, agent: Option<String>, prompt: Option<String>) -> Self {
        Self {
            run,
            agent,
            prompt,
            agent_prompt: None,
            fix: Vec::new(),
            last_message: None,
            note: None,
            issue: None,
        }
    }
}

/// A check that has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    /// The step that ran the check, which its [`StepLog`] has too. A check that kept
    /// its result has the step of the run in which it ran.
    pub step: String,
    /// The run that the check belongs to, counted from 1.
    pub run: u32,
    /// The recorded result.
    #[serde(flatten)]
    pub result: CheckResult,
}

/// A check that has no result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnfinishedCheck {
    /// The step of the check, as in [`CheckReport`].
    pub step: String,
    /// The run that the check belongs to, counted from 1.
    pub run: u32,
    /// The name of the check, from the configuration of that run.
    pub name: String,
    /// Why it has no result.
    pub state: UnfinishedState,
}

/// Why a check has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnfinishedState {
    /// It runs now.
    Running,
    /// It was started, and the run was cut short before it ended.
    Stopped,
    /// It is the `waiting_check` of the task.
    Waiting,
    /// Its turn comes after that of the checks before it.
    ToCome,
    /// It never started and will not in this run: an earlier check failed the task, or
    /// the run was cut short.
    DidNotRun,
}

/// Where the output of one step of a task is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLog {
    /// `setup`, `agent`, or `check-<number>` in the first run, and the same after
    /// `run-<run>/` in a later one. Unique among the steps of the
    /// task.
    pub step: String,
    /// The run that the step belongs to, counted from 1.
    pub run: u32,
    /// What a person calls the step: the name of the check, `setup`, or `agent`.
    /// The same as `step` for a check whose name was not recorded.
    pub name: String,
    /// Whether the step has ended, so that its files no longer change.
    pub ended: bool,
    /// The file that holds the standard output.
    pub stdout: PathBuf,
    /// The file that holds the standard error.
    pub stderr: PathBuf,
}

/// What the events say about the checks of one run.
#[derive(Debug, Default)]
struct RunChecks {
    /// Every check that the run is to have. Empty for a run from before they were
    /// recorded.
    planned: Vec<PlannedCheck>,
    /// The checks that have ended.
    ended: Vec<CheckResult>,
    /// The name of the check that was started and has no result, if there is
    /// one. It stays when the run was cut short, so that the log still has its
    /// name.
    running: Option<String>,
}

/// Reads the details of task `id`, whose log directory is `logs`.
///
/// # Errors
///
/// Returns [`Error::TaskNotFound`] if there is no such task. Also fails as
/// [`EventStore::events`] does.
pub(crate) fn details(store: &EventStore, logs: &Path, id: TaskId) -> Result<TaskDetails, Error> {
    // Read before the events, so that a task that ends meanwhile is never
    // reported as ended without its last results.
    let task = store.task(id)?;
    let events = store.events(id)?;
    Ok(describe(task, logs, events))
}

/// What the checks and a person found about the changes of a task. A retry and a
/// conversation start without any of it, because the agent may change them.
#[derive(Debug, Default)]
struct Found {
    /// The run that found it.
    run: u32,
    commit: Option<String>,
    diff: Option<DiffSummary>,
    risk: Option<Risk>,
    signals: Vec<Signal>,
    decision: Option<Decision>,
}

/// Describes `task`, whose log directory is `logs`, as of `events`, which are those
/// of the task up to its state.
#[expect(
    clippy::too_many_lines,
    reason = "it has one arm for each kind of event"
)]
pub(crate) fn describe(task: Task, logs: &Path, events: Vec<RecordedEvent>) -> TaskDetails {
    let agent_runs = agent_runs(&events);
    let interactive = agent_runs.last().is_some_and(|(_, talks)| *talks);
    let limits = recheck::limits(&events);
    let last_run = current_run(&events);
    let mut scope = Vec::new();
    let mut runs = vec![RunChecks::default()];
    let mut found = Found {
        run: 1,
        ..Found::default()
    };
    // What holds again if an agent changed nothing.
    let mut before_run = Found::default();
    let mut stopped_in = 1;
    let mut back_in_run = None;
    let steps = recheck::steps(&events);
    for recorded in events {
        let number = u32::try_from(runs.len()).unwrap_or(u32::MAX);
        let run = runs.last_mut().expect("there is a run");
        match recorded.event {
            Event::CommitRecorded(recorded) => found.commit = Some(recorded.commit),
            Event::DiffSummaryRecorded(summary) => found.diff = Some(summary),
            Event::ChecksPlanned(planned) => run.planned = planned.checks,
            Event::CheckStarted(started) => run.running = Some(started.name),
            Event::CheckResult(result) => {
                run.running = None;
                run.ended.push(result);
            }
            Event::RiskJudged(judged) => found.risk = Some(judged),
            Event::SignalsFound(signals) => found.signals = signals.signals,
            Event::TaskCreated(created) => scope = created.scope,
            Event::StateChanged(change) => {
                if change.starts_run() {
                    runs.push(RunChecks::default());
                    if change.retry.is_some() {
                        before_run = std::mem::take(&mut found);
                    }
                    found.run = number + 1;
                    found.risk = None;
                    found.signals.clear();
                    back_in_run = None;
                }
                if change.back_from.is_some() {
                    back_in_run = Some(stopped_in);
                }
                if change.goes_back() {
                    found = std::mem::take(&mut before_run);
                } else if !change.from.is_finished() && change.to.is_finished() {
                    stopped_in = number;
                }
                found.decision = change.decision.or(found.decision);
                if change.retry.is_some() {
                    (found.commit, found.diff, found.decision) = (None, None, None);
                }
            }
            Event::AgentPrompted(_)
            | Event::NoteLeft(_)
            | Event::CheckWaiting(_)
            | Event::ProcessGroupStarted(_)
            | Event::WorktreeCreated(_)
            | Event::WorktreePrepared(_)
            | Event::RefsChanged(_)
            | Event::PullRequestRecorded(_)
            | Event::PullRequestObserved(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::IssueOpened(_)
            | Event::ConfigRecorded(_) => {}
        }
    }
    let Reports {
        checks,
        unfinished_checks,
        logs,
    } = reports(&runs, steps, logs, &task);
    let agent_runs = with_last_messages(agent_runs, &logs);
    let last = agent_runs.last().cloned();
    let (agent, prompt, agent_prompt) = last.map_or((None, None, None), |last| {
        (last.agent, last.prompt, last.agent_prompt)
    });
    let Found {
        run: settled_in,
        commit,
        diff,
        risk,
        signals,
        decision,
    } = found;
    TaskDetails {
        worktree: task.worktree.clone(),
        pull_request: task.pull_request.clone(),
        pull_request_status: task.pull_request_status.clone(),
        pull_request_unreachable: task.pull_request_unreachable.clone(),
        push_failed: task.push_failed.clone(),
        issue: task.issue.clone(),
        task: task.into(),
        agent,
        interactive,
        prompt,
        scope,
        agent_prompt,
        agent_runs,
        commit,
        runs: last_run,
        back_in_run,
        settled_in_run: (settled_in != last_run).then_some(settled_in),
        checks,
        unfinished_checks,
        limits,
        risk,
        signals,
        decision,
        diff,
        logs,
    }
}

/// Every run of the agent, without its last message, and whether the user talks to the
/// agent in it.
fn agent_runs(events: &[RecordedEvent]) -> Vec<(AgentReport, bool)> {
    let mut run = 1;
    let mut interactive = false;
    let mut reports: Vec<(AgentReport, bool)> = Vec::new();
    for recorded in events {
        match &recorded.event {
            Event::TaskCreated(created) => {
                interactive = created.interactive;
                let report = AgentReport::new(run, created.agent.clone(), created.prompt.clone());
                reports.push((report, interactive));
            }
            Event::AgentPrompted(prompted) => {
                if let Some((last, _)) = reports.last_mut() {
                    last.agent = Some(prompted.agent.clone());
                    last.agent_prompt = Some(prompted.prompt.clone());
                }
            }
            Event::NoteLeft(note) => {
                if let Some((last, _)) = reports.last_mut() {
                    last.note = Some(note.clone());
                }
            }
            Event::IssueOpened(opened) => {
                let mut all = reports.iter_mut();
                if let Some((report, _)) = all.find(|(report, _)| report.run == opened.run) {
                    report.issue = Some(opened.issue.clone());
                }
            }
            Event::StateChanged(change) => {
                run += u32::from(change.starts_run());
                interactive = change.interactive().unwrap_or(interactive);
                if let Some(retry) = &change.retry {
                    let report = AgentReport {
                        fix: retry.fix.clone(),
                        ..AgentReport::new(run, Some(retry.agent.clone()), retry.prompt.clone())
                    };
                    reports.push((report, interactive));
                }
            }
            _ => {}
        }
    }
    reports
}

/// Each run of the agent with its last message from `logs`. A run in which the user
/// talked to the agent has none, because its log holds what its terminal showed.
fn with_last_messages(runs: Vec<(AgentReport, bool)>, logs: &[StepLog]) -> Vec<AgentReport> {
    runs.into_iter()
        .map(|(report, talks)| AgentReport {
            last_message: last_message(report.run, logs).filter(|_| !talks),
            ..report
        })
        .collect()
}

/// The last message of the agent of run `run`, if it has ended and its log is in `logs`.
fn last_message(run: u32, logs: &[StepLog]) -> Option<LastMessage> {
    let step = task_log::step_id(run, &Step::Agent.id());
    let log = logs.iter().find(|log| log.step == step && log.ended)?;
    note::last_message(&log.stdout).unwrap_or_else(|error| {
        tracing::error!(path = %log.stdout.display(), %error, "could not read a task log");
        None
    })
}

/// The checks and the logs of every run.
#[derive(Debug, Default)]
struct Reports {
    checks: Vec<CheckReport>,
    unfinished_checks: Vec<UnfinishedCheck>,
    logs: Vec<StepLog>,
}

/// Describes the `runs` of `task`, whose log directory is `logs`. `steps` are those that
/// ran the ended checks of all runs, in their order.
fn reports(runs: &[RunChecks], steps: Vec<String>, logs: &Path, task: &Task) -> Reports {
    let mut reports = Reports::default();
    let mut steps = steps.into_iter();
    for (index, run_checks) in runs.iter().enumerate() {
        let run = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let ended = run_checks.ended.iter().zip(steps.by_ref());
        reports
            .checks
            .extend(ended.map(|(result, step)| CheckReport {
                step,
                run,
                result: result.clone(),
            }));
        // Only the last run can still be going on.
        let current = (index + 1 == runs.len()).then_some(task);
        let state = current.map(|task| task.state);
        let files = task_log::existing(&task_log::run_dir(logs, run));
        let unfinished = unfinished_checks(run, run_checks, &files, current);
        reports.unfinished_checks.extend(unfinished);
        reports.logs.extend(
            files
                .into_iter()
                .map(|files| step_log(files, run, run_checks, state)),
        );
    }
    reports
}

/// The planned checks of run `run` that have no result. `files` are its logs, and
/// `current` is the task if the run is the last one, and `None` if it is over.
fn unfinished_checks(
    run: u32,
    checks: &RunChecks,
    files: &[LogFiles],
    current: Option<&Task>,
) -> Vec<UnfinishedCheck> {
    let is_over = current.is_none_or(|task| task.state.is_finished());
    let waiting = current.and_then(|task| task.waiting_check.as_ref());
    let waiting = waiting.and_then(|waiting| usize::try_from(waiting.number).ok());
    let has_failed = checks
        .ended
        .iter()
        .any(|check| check.on_fail == OnFail::Fail && check.outcome != CheckOutcome::Passed);
    let next = checks.ended.len() + 1;
    let state_of = |number: usize, on_fail: OnFail| {
        // A log can be newer than the events.
        let has_started = (number == next && checks.running.is_some())
            || files.iter().any(|log| log.step == Step::Check(number));
        match (has_started, is_over) {
            (true, true) => UnfinishedState::Stopped,
            (true, false) => UnfinishedState::Running,
            (false, true) => UnfinishedState::DidNotRun,
            (false, false) if waiting == Some(number) => UnfinishedState::Waiting,
            (false, false) if has_failed && on_fail == OnFail::Review => UnfinishedState::DidNotRun,
            (false, false) => UnfinishedState::ToCome,
        }
    };
    let planned = (1..).zip(&checks.planned).skip(checks.ended.len());
    planned
        .map(|(number, check)| UnfinishedCheck {
            step: task_log::step_id(run, &task_log::check_step(number)),
            run,
            name: check.name.clone(),
            state: state_of(number, check.on_fail),
        })
        .collect()
}

/// Describes the log `files` of a step of run `run`. `checks` are what the
/// events say about the checks of that run, and `state` is the state of the
/// task if the run is the last one, and `None` if it is over.
fn step_log(files: LogFiles, run: u32, checks: &RunChecks, state: Option<TaskState>) -> StepLog {
    use TaskState::{Preparing, Queued, Running, Verifying};

    let LogFiles {
        step,
        stdout,
        stderr,
    } = files;
    // A log can be newer than `state`, so a step has ended only if the task is
    // past it, not merely somewhere else.
    let past = |active: &[TaskState]| state.is_none_or(|state| !active.contains(&state));
    let (name, ended) = match step {
        Step::Setup => (Some("setup"), past(&[Queued, Preparing])),
        Step::Agent => (Some("agent"), past(&[Queued, Preparing, Running])),
        Step::Check(number) => {
            let ended = checks.ended.get(number - 1).map(|check| &*check.name);
            let is_next = number == checks.ended.len() + 1;
            (
                ended.or(checks.running.as_deref().filter(|_| is_next)),
                ended.is_some() || past(&[Queued, Preparing, Running, Verifying]),
            )
        }
    };
    let step = task_log::step_id(run, &step.id());
    StepLog {
        name: name.map_or_else(|| step.clone(), str::to_owned),
        run,
        ended,
        step,
        stdout,
        stderr,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::TempHome;

    use super::UnfinishedState::{self, DidNotRun, Running, Stopped, ToCome, Waiting};
    use super::{TaskDetails, TaskReport, details};
    use crate::activity::Activity;
    use crate::config::OnFail::{self, Fail, Review};
    use crate::config::RiskLevel;
    use crate::event::{
        AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned,
        CommitRecorded, Decider, Decision, DiffSummary, IssueOpened, NoteIssue, OtherTask,
        PlannedCheck, Retry, Risk, Signal, SignalKind, SignalsFound, StateChanged, TaskCreated,
        Verdict,
    };
    use crate::paths::NookDir;
    use crate::retry::History;
    use crate::store::EventStore;
    use crate::task::{Task, TaskId, TaskState};
    use crate::task_log;
    use crate::transition::Trigger;

    /// A task in the project `app` whose events and log files are written step
    /// by step.
    struct Fixture {
        _home: TempHome,
        store: EventStore,
        task: Task,
        logs: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let nook = NookDir::new(home.nook_dir());
            let project = "app".parse().unwrap();
            let mut store = EventStore::open(&nook, &project).unwrap();
            let created = TaskCreated::new(
                Trigger::Run,
                "nook/1".to_owned(),
                PathBuf::from("/w"),
                "run".to_owned(),
            );
            let task = store.create_task(|_| created.unwrap()).unwrap();
            let logs = nook.task_logs(&project, task.id);
            Self {
                _home: home,
                store,
                task,
                logs,
            }
        }

        fn change(&mut self, trigger: Trigger) {
            let change = StateChanged::new(self.task.state, trigger, "test".to_owned());
            self.task = self
                .store
                .change_state(self.task.id, change.unwrap())
                .unwrap();
        }

        /// Starts check `number` of `total` called `name` and, unless `ends` is
        /// `None`, ends it, and writes its logs in the directory of `run`.
        fn check(&mut self, run: u32, number: u32, name: &str, ends: Option<CheckOutcome>) {
            self.starts(number, name);
            if let Some(outcome) = ends {
                self.ends(name, OnFail::Fail, outcome);
            }
            self.write_logs(run, number);
        }

        fn plan(&mut self, gates: &[(&str, OnFail)]) {
            let checks = gates.iter().map(|&(name, on_fail)| PlannedCheck {
                name: name.to_owned(),
                on_fail,
            });
            let planned = ChecksPlanned {
                checks: checks.collect(),
            };
            self.store
                .record_checks_planned(self.task.id, planned)
                .unwrap();
        }

        fn starts(&mut self, number: u32, name: &str) {
            let started = CheckStarted {
                name: name.to_owned(),
                number,
                total: 2,
            };
            self.store
                .record_check_started(self.task.id, started)
                .unwrap();
        }

        fn ends(&mut self, name: &str, on_fail: OnFail, outcome: CheckOutcome) {
            let result = CheckResult {
                name: name.to_owned(),
                on_fail,
                outcome,
                exit_code: Some(0),
                duration: Duration::ZERO,
                commit: "c0ffee".to_owned(),
                config_commit: "c0f1".to_owned(),
                env_hash: "e1".to_owned(),
                timeout: None,
                taken_from: None,
            };
            self.store.record_check(self.task.id, result).unwrap();
        }

        fn write_logs(&self, run: u32, number: u32) {
            let dir = task_log::run_dir(&self.logs, run);
            fs::create_dir_all(&dir).unwrap();
            let step = task_log::check_step(number as usize);
            for stream in ["stdout", "stderr"] {
                fs::write(dir.join(format!("{step}.{stream}")), "").unwrap();
            }
        }

        fn signal(&mut self, detail: &str) {
            let signals = vec![Signal {
                kind: SignalKind::NoGate,
                subject: None,
                detail: detail.to_owned(),
            }];
            let found = SignalsFound { signals };
            self.store.record_signals(self.task.id, found).unwrap();
        }

        /// Starts another run of the agent.
        fn retry(&mut self, trigger: Trigger, to: TaskState, interactive: bool) {
            let change = StateChanged::new(self.task.state, trigger, "test".to_owned());
            let change = StateChanged {
                to,
                retry: Some(Retry {
                    prompt: None,
                    agent: "plain".to_owned(),
                    interactive: Some(interactive),
                    fix: Vec::new(),
                }),
                ..change.unwrap()
            };
            self.task = self.store.change_state(self.task.id, change).unwrap();
        }

        /// Ends a conversation in which nothing happened.
        fn go_back(&mut self) {
            let events = self.store.events(self.task.id).unwrap();
            let stop = History::read(&events).stopped.unwrap();
            let back = StateChanged::back_to(stop);
            self.task = self.store.change_state(self.task.id, back).unwrap();
        }

        fn decide(&mut self, verdict: Verdict) {
            let decision = Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict,
            };
            let change = StateChanged::decided(self.task.state, decision).unwrap();
            self.task = self.store.change_state(self.task.id, change).unwrap();
        }

        /// Writes what the agent of `run` printed.
        fn agent_says(&self, run: u32, text: &str) {
            let dir = task_log::run_dir(&self.logs, run);
            fs::create_dir_all(&dir).unwrap();
            fs::write(task_log::agent_stdout(&dir), text).unwrap();
        }

        fn details(&self) -> TaskDetails {
            details(&self.store, &self.logs, self.task.id).unwrap()
        }
    }

    /// The step, run, name, and whether it has ended, of each log.
    fn logs(details: &TaskDetails) -> Vec<(&str, u32, &str, bool)> {
        let logs = details.logs.iter();
        logs.map(|log| (&*log.step, log.run, &*log.name, log.ended))
            .collect()
    }

    #[test]
    fn each_run_has_the_last_message_and_the_note_of_its_agent() {
        let mut fixture = Fixture::new();
        let messages = |fixture: &Fixture| -> Vec<(u32, Option<String>)> {
            let runs = fixture.details().agent_runs.into_iter();
            runs.map(|run| (run.run, run.last_message.map(|message| message.text)))
                .collect()
        };
        let said = |text: &str| Some(text.to_owned());
        fixture.change(Trigger::PreparationSucceeded);
        fixture.agent_says(1, "working\n");
        assert_eq!(messages(&fixture), [(1, None)], "it is not its last yet");

        // The daemon was killed, so nothing says how the agent ended.
        fixture.change(Trigger::DaemonCrashed);
        assert_eq!(messages(&fixture), [(1, said("working"))]);

        fixture.change(Trigger::Recheck);
        fixture.change(Trigger::CheckFailed);
        fixture.retry(Trigger::Retry, TaskState::Preparing, false);
        fixture.change(Trigger::PreparationSucceeded);
        fixture.agent_says(3, "second\n");
        let note = AgentNote {
            text: "look".to_owned(),
            is_cut: false,
            is_complete: true,
        };
        { fixture.store.record_note(fixture.task.id, note.clone()) }.unwrap();
        fixture.change(Trigger::AgentSucceeded);
        assert_eq!(
            messages(&fixture),
            [(1, said("working")), (3, said("second"))]
        );

        // The log of a conversation holds what its terminal showed.
        fixture.change(Trigger::CheckFailed);
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.agent_says(4, "a screen\n");
        fixture.change(Trigger::AgentSucceeded);
        assert_eq!(
            messages(&fixture),
            [(1, said("working")), (3, said("second")), (4, None)]
        );
        let details = fixture.details();
        assert!(details.interactive);
        let notes: Vec<_> = details.agent_runs.into_iter().map(|run| run.note).collect();
        assert_eq!(notes, [None, Some(note), None]);

        // An issue belongs to the run whose note it is from, also after a later run.
        let issue = NoteIssue {
            number: 61,
            url: "https://github.com/yournook/app/issues/61".to_owned(),
        };
        let opened = IssueOpened {
            run: 3,
            issue: issue.clone(),
        };
        { fixture.store.record_issue(fixture.task.id, opened) }.unwrap();
        let runs = fixture.details().agent_runs.into_iter();
        let issues: Vec<_> = runs.map(|run| run.issue).collect();
        assert_eq!(issues, [None, Some(issue), None]);

        fs::remove_dir_all(&fixture.logs).unwrap();
        assert_eq!(messages(&fixture), [(1, None), (3, None), (4, None)]);
    }

    #[test]
    fn the_checks_logs_risk_and_signals_of_several_runs_are_told_apart() {
        use CheckOutcome::Passed;

        let mut fixture = Fixture::new();
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::AgentSucceeded);
        fixture.check(1, 1, "fmt", Some(Passed));
        fixture.check(1, 2, "test", Some(Passed));
        let risk = Risk {
            level: RiskLevel::Medium,
            rules: Vec::new(),
        };
        fixture
            .store
            .record_risk(fixture.task.id, risk.clone())
            .unwrap();
        fixture.signal("first");
        fixture.change(Trigger::SignalsFound);
        let details = fixture.details();
        assert_eq!(details.runs, 1);
        assert_eq!(details.signals.len(), 1);
        assert_eq!(details.risk, Some(risk));

        // The second run is cut short while its second check runs.
        fixture.change(Trigger::Recheck);
        fixture.check(2, 1, "fmt", Some(Passed));
        fixture.check(2, 2, "test", None);
        let details = fixture.details();
        assert_eq!(details.runs, 2);
        assert_eq!(details.signals, []);
        assert_eq!(details.risk, None);
        assert_eq!(
            logs(&details),
            [
                ("check-1", 1, "fmt", true),
                ("check-2", 1, "test", true),
                ("run-2/check-1", 2, "fmt", true),
                ("run-2/check-2", 2, "test", false),
            ]
        );

        fixture.change(Trigger::Interrupted);
        fixture.change(Trigger::Recheck);
        fixture.check(3, 1, "fmt", Some(Passed));
        fixture.check(3, 2, "test", Some(Passed));
        fixture.signal("third");
        fixture.change(Trigger::SignalsFound);
        let details = fixture.details();

        assert_eq!(details.runs, 3);
        let steps: Vec<(&str, u32)> = details
            .checks
            .iter()
            .map(|check| (&*check.step, check.run))
            .collect();
        assert_eq!(
            steps,
            [
                ("check-1", 1),
                ("check-2", 1),
                ("run-2/check-1", 2),
                ("run-3/check-1", 3),
                ("run-3/check-2", 3),
            ]
        );
        let details_signals: Vec<&str> = details.signals.iter().map(|s| &*s.detail).collect();
        assert_eq!(details_signals, ["third"]);
        // The check that was cut short keeps its name, and its log has ended.
        assert_eq!(
            logs(&details),
            [
                ("check-1", 1, "fmt", true),
                ("check-2", 1, "test", true),
                ("run-2/check-1", 2, "fmt", true),
                ("run-2/check-2", 2, "test", true),
                ("run-3/check-1", 3, "fmt", true),
                ("run-3/check-2", 3, "test", true),
            ]
        );
        assert_eq!(details.task.state, TaskState::NeedsReview);
        // These runs are from before the names of the checks were recorded.
        assert_eq!(details.unfinished_checks, []);
    }

    #[test]
    fn after_a_conversation_in_which_nothing_happened_all_is_as_it_was_before() {
        let mut fixture = verifying(&[("test", Fail)]);
        let committed = CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        };
        { fixture.store.record_commit(fixture.task.id, committed) }.unwrap();
        let summary = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        { fixture.store.record_diff_summary(fixture.task.id, summary) }.unwrap();
        fixture.check(1, 1, "test", Some(CheckOutcome::Passed));
        let risk = Risk {
            level: RiskLevel::Medium,
            rules: Vec::new(),
        };
        fixture.store.record_risk(fixture.task.id, risk).unwrap();
        fixture.signal("first");
        fixture.change(Trigger::SignalsFound);
        fixture.decide(Verdict::Rejected {
            reason: "Use a table".to_owned(),
        });
        let before = fixture.details();
        assert_eq!((before.back_in_run, before.checked_run()), (None, 1));

        for runs in [2, 3] {
            fixture.retry(Trigger::Talk, TaskState::Running, true);
            let talking = fixture.details();
            assert_eq!((talking.back_in_run, talking.decision), (None, None));
            fixture.go_back();

            let after = fixture.details();
            assert_eq!((after.runs, after.back_in_run), (runs, Some(1)));
            assert_eq!(after.checked_run(), 1);
            let expected = TaskDetails {
                interactive: true,
                agent: Some("plain".to_owned()),
                agent_runs: after.agent_runs.clone(),
                runs,
                back_in_run: Some(1),
                settled_in_run: Some(1),
                ..before.clone()
            };
            assert_eq!(after, expected);
        }

        fixture.change(Trigger::Recheck);
        let again = fixture.details();
        assert_eq!((again.back_in_run, again.checked_run()), (None, 4));
    }

    #[test]
    fn the_gates_of_an_earlier_run_do_not_speak_for_a_run_without_one() {
        // The person approved what the retry did, which no gate has seen.
        let mut fixture = verifying(&[("test", Fail)]);
        fixture.check(1, 1, "test", Some(CheckOutcome::Failed));
        fixture.change(Trigger::CheckFailed);
        fixture.retry(Trigger::Retry, TaskState::Preparing, false);
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::AgentSucceeded);
        fixture.change(Trigger::SignalsFound);
        fixture.decide(Verdict::Approved { reason: None });

        let details = fixture.details();
        assert_eq!((details.runs, details.checked_run()), (2, 2));

        // A fix that changed nothing leaves the task as that run did.
        fixture.retry(Trigger::Fix, TaskState::Preparing, false);
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::NothingChanged);
        let details = fixture.details();
        assert_eq!((details.runs, details.checked_run()), (3, 2));
    }

    #[test]
    fn a_task_goes_back_to_the_last_run_that_its_state_is_from() {
        // A run without a change leaves the task as it was after the first one.
        let mut fixture = verifying(&[("test", Fail)]);
        fixture.change(Trigger::ChecksPassed);
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.change(Trigger::NothingChanged);
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.go_back();
        assert_eq!(fixture.details().back_in_run, Some(1));

        // One that had checks does not, and neither does one that ended in an error.
        let mut fixture = verifying(&[("test", Fail)]);
        fixture.change(Trigger::CheckFailed);
        fixture.change(Trigger::Recheck);
        fixture.change(Trigger::CheckFailed);
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.go_back();
        assert_eq!(fixture.details().back_in_run, Some(2));
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.change(Trigger::Interrupted);
        fixture.retry(Trigger::Talk, TaskState::Running, true);
        fixture.go_back();
        assert_eq!(fixture.task.state, TaskState::Error);
        assert_eq!(fixture.details().back_in_run, Some(4));
    }

    #[test]
    fn only_a_task_in_which_something_runs_has_an_activity() {
        let printed = UNIX_EPOCH + Duration::from_secs(100);
        let activity = |waits_for_user| Activity {
            last_output: Some(printed),
            waits_for_user,
        };
        let mut fixture = Fixture::new();
        let told = |fixture: &Fixture, now, check_runs| {
            let mut report = TaskReport::from(fixture.task.clone());
            report.tell(now, check_runs);
            report
        };
        let preparing = told(&fixture, Some(activity(true)), false);
        assert_eq!(preparing.activity, None);
        fixture.change(Trigger::PreparationSucceeded);
        let running = told(&fixture, Some(activity(true)), false);
        assert!(running.waits_for_user());
        let after = |seconds| running.quiet_for(printed + Duration::from_secs(seconds));
        assert_eq!(
            (after(59), after(60)),
            (None, Some(Duration::from_secs(60)))
        );
        assert!(!told(&fixture, Some(activity(false)), false).waits_for_user());
        let silent = told(&fixture, None, false);
        assert!(!silent.waits_for_user());
        assert_eq!(silent.quiet_for(printed), None);

        fixture.change(Trigger::AgentSucceeded);
        assert_eq!(told(&fixture, Some(activity(false)), false).activity, None);
        let checking = told(&fixture, Some(activity(false)), true);
        assert_eq!(checking.activity, Some(activity(false)));
    }

    /// A Verifying task that is to run the `gates`.
    fn verifying(gates: &[(&str, OnFail)]) -> Fixture {
        let mut fixture = Fixture::new();
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::AgentSucceeded);
        fixture.plan(gates);
        fixture
    }

    /// The step, name, and state of each check without a result.
    fn unfinished(fixture: &Fixture) -> Vec<(String, String, UnfinishedState)> {
        let checks = fixture.details().unfinished_checks.into_iter();
        checks
            .map(|check| (check.step, check.name, check.state))
            .collect()
    }

    fn is(step: &str, name: &str, state: UnfinishedState) -> (String, String, UnfinishedState) {
        (step.to_owned(), name.to_owned(), state)
    }

    #[test]
    fn the_checks_of_a_run_are_known_before_they_run() {
        let mut fixture = verifying(&[("fmt", Fail), ("test", Fail), ("mutants", Review)]);
        let to_come = [
            is("check-1", "fmt", ToCome),
            is("check-2", "test", ToCome),
            is("check-3", "mutants", ToCome),
        ];
        assert_eq!(unfinished(&fixture), to_come);

        fixture.check(1, 1, "fmt", Some(CheckOutcome::Passed));
        assert_eq!(unfinished(&fixture), to_come[1..]);
        fixture.check(1, 2, "test", None);
        let runs = is("check-2", "test", Running);
        assert_eq!(unfinished(&fixture), [runs, to_come[2].clone()]);
    }

    #[test]
    fn a_check_runs_as_soon_as_its_event_or_its_log_is_there() {
        let mut fixture = verifying(&[("fmt", Fail), ("test", Fail)]);
        let expected = [is("check-1", "fmt", Running), is("check-2", "test", ToCome)];
        fixture.write_logs(1, 1);
        assert_eq!(unfinished(&fixture), expected);

        fs::remove_dir_all(&fixture.logs).unwrap();
        fixture.starts(1, "fmt");
        assert_eq!(unfinished(&fixture), expected);
    }

    #[test]
    fn after_a_check_that_failed_the_task_only_the_gates_for_review_do_not_run() {
        for outcome in [CheckOutcome::Failed, CheckOutcome::TimedOut] {
            let gates = [("fmt", Fail), ("test", Fail), ("mutants", Review)];
            let mut fixture = verifying(&gates);
            fixture.check(1, 1, "fmt", Some(outcome));
            let mutants = is("check-3", "mutants", DidNotRun);
            let test = is("check-2", "test", ToCome);
            assert_eq!(unfinished(&fixture), [test, mutants.clone()]);

            fixture.check(1, 2, "test", Some(CheckOutcome::Passed));
            fixture.change(Trigger::CheckFailed);
            assert_eq!(unfinished(&fixture), [mutants]);
        }
    }

    #[test]
    fn after_a_gate_for_review_that_did_not_pass_the_others_are_still_to_come() {
        let mut fixture = verifying(&[("mutants", Review), ("coverage", Review)]);
        fixture.starts(1, "mutants");
        fixture.ends("mutants", Review, CheckOutcome::Failed);
        let coverage = is("check-2", "coverage", ToCome);
        assert_eq!(unfinished(&fixture), [coverage]);
    }

    #[test]
    fn a_check_that_waits_for_another_task_is_not_still_to_come() {
        let mut fixture = verifying(&[("mutants", Review), ("coverage", Review)]);
        let waiting = CheckWaiting {
            name: "mutants".to_owned(),
            number: 1,
            total: 2,
            waits_for: OtherTask {
                project: None,
                task: TaskId::new(19).unwrap(),
            },
        };
        { fixture.store.record_check_waiting(fixture.task.id, waiting) }.unwrap();
        let coverage = is("check-2", "coverage", ToCome);
        let mutants = is("check-1", "mutants", Waiting);
        assert_eq!(unfinished(&fixture), [mutants, coverage.clone()]);

        fixture.check(1, 1, "mutants", None);
        let mutants = is("check-1", "mutants", Running);
        assert_eq!(unfinished(&fixture), [mutants, coverage]);
    }

    #[test]
    fn the_checks_of_a_run_that_was_cut_short_stopped_or_did_not_run() {
        let mut fixture = verifying(&[("fmt", Fail), ("test", Fail)]);
        fixture.check(1, 1, "fmt", None);
        fixture.change(Trigger::Interrupted);
        let first = [
            is("check-1", "fmt", Stopped),
            is("check-2", "test", DidNotRun),
        ];
        assert_eq!(unfinished(&fixture), first);

        // Another run has other checks, and those of the first one stay as they are.
        fixture.change(Trigger::Recheck);
        assert_eq!(unfinished(&fixture), first);
        fixture.plan(&[("lint", Fail)]);
        let second = is("run-2/check-1", "lint", ToCome);
        assert_eq!(unfinished(&fixture), [&first[..], &[second]].concat());
        let runs = fixture.details().unfinished_checks.into_iter();
        assert_eq!(runs.map(|check| check.run).collect::<Vec<_>>(), [1, 1, 2]);
    }
}
