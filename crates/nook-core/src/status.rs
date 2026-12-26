//! What `nook status` tells about a task.
//!
//! The types here are part of the wire format of [`crate::protocol`], and
//! `nook status --json` prints them as they are. `docs/status-json.md`
//! describes that output, so a change here has to update it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::account::DEFAULT;
use crate::activity::Activity;
use crate::config::OnFail;
use crate::dependency::{Blocker, Holder};
use crate::disk_use::DiskUse;
use crate::during::GatesDuring;
use crate::event::{
    AccountUsed, AgentExtended, AgentNote, CheckOutcome, CheckResult, CheckWaiting, Decision,
    DiffSummary, IssueChange, LeftProcess, MadeEntry, NoteIssue, OperationRefused, PullRequest,
    PushFailed, RefChange, Risk, Signal, UpdateConflict, unix_millis,
};
use crate::file_plan::PlaceInFile;
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::{self, GateLimit};
use crate::next_start::StartReport;
use crate::note::{self, LastMessage};
use crate::operation;
use crate::pattern::PathPattern;
use crate::pull_request::{
    self, CiRerun, Problem, PullRequestStatus, PullRequestUnreachable, Readiness,
};
use crate::queue::{Priority, Turn};
use crate::reach::{Reach, ReposGiven};
use crate::requests::AskedPart;
pub use crate::resume::IfResumed;
use crate::store::EventStore;
use crate::task::history::{History, Run};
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
    /// The tasks that a Waiting task needs and that are not done, with their states as
    /// they are now. Empty for any other task.
    pub held_back_by: Vec<Holder>,
    /// The issues that block that of the task on GitHub, see [`Task::blocked_by`].
    pub blocked_by: Vec<Blocker>,
    /// What the user has to know about the earlier tasks whose changes its branch has, see
    /// [`Task::about_earlier`].
    pub about_earlier: Option<String>,
    /// The priority that the user or the labels of its issue gave it.
    pub priority: Priority,
    /// Where a Waiting or Queued task is among those that start, and since when it waits.
    /// `None` for any other task.
    pub turn: Option<Box<Turn>>,
    /// What the agent or the check that runs is doing, or `None` if none runs.
    pub activity: Option<Activity>,
    /// What Nook did and will do to start it again by itself.
    #[serde(flatten)]
    pub starts: Box<StartReport>,
    /// The file that it was created from, unless that has dropped it since.
    #[serde(default)]
    pub from_file: Option<Box<PlaceInFile>>,
}

impl From<Task> for TaskReport {
    fn from(task: Task) -> Self {
        Self {
            about_earlier: task.about_earlier(),
            starts: Box::new(StartReport::of(&task)),
            from_file: task.from_file.map(|from| Box::new((*from).into())),
            id: task.id,
            branch: task.branch,
            state: task.state,
            reason: task.reason,
            waiting_check: task.waiting_check,
            held_back_by: task.held_back_by,
            blocked_by: task.blocked_by,
            priority: task.priority,
            turn: task.turn,
            activity: task.activity,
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
    /// The name of the agent of its last run, or `None` for a task without one, in which
    /// Nook tries the gates.
    pub agent: Option<String>,
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// What the user wrote for the last run of the agent, or `None` for an interactive or a
    /// resumed run without a prompt.
    pub prompt: Option<String>,
    /// The issue on GitHub that the task was made from, with its text as the agent gets it.
    pub issue: Option<Issue>,
    /// What became of the issue on GitHub since, if Nook follows it.
    pub issue_change: IssueChange,
    /// The files that the user expects the task to change, or empty if the user
    /// gave no scope.
    pub scope: Vec<PathPattern>,
    /// The projects that its agents can read, or `None` if that is only its own.
    pub reach: Option<Reach>,
    /// The whole text that the agent got in its last run, once it was started with
    /// one.
    pub agent_prompt: Option<String>,
    /// Every run of the agent, in order. A recheck has none. The fields above are
    /// those of the last one.
    pub agent_runs: Vec<AgentReport>,
    /// Each part of what the task was asked, in the order in which it was added. What Nook wrote
    /// for a fix is not in it.
    #[serde(default)]
    pub asked: Vec<AskedPart>,
    /// Where the task branch started, once Nook has created it.
    pub start: Option<StartedAt>,
    /// The commit to verify, once the agent has ended. A retry starts without one.
    pub commit: Option<String>,
    /// How many runs the task has had, as in [`Task::runs`].
    pub runs: u32,
    /// The run that the state is from, if every later one was a conversation in which
    /// nothing happened. The task is then as it was after this run.
    pub back_in_run: Option<u32>,
    /// The run that the state is from, if the agent of every later one changed nothing: it
    /// had a conversation or was to fix something. `nook status --json` does not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_in_run: Option<u32>,
    /// Why Nook began the last run by itself, and why it then began the checks of that run again,
    /// as far as it did.
    #[serde(default)]
    pub began_again: Vec<String>,
    /// Why the task cannot be resumed now, or `None` if it can. Nook looks for the record of the
    /// conversation each time.
    pub cannot_resume: Option<String>,
    /// What a resume without a text does now, if one is possible. `nook status --json` does not
    /// have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_resumed: Option<IfResumed>,
    /// The checks that have ended in every run, in the order they ran.
    pub checks: Vec<CheckReport>,
    /// The checks without a result in every run, in the order they run, which is after
    /// `checks`. A run has none until its checks begin.
    pub unfinished_checks: Vec<UnfinishedCheck>,
    /// The limits that the user gave gates of the task when they did not finish, the
    /// last one for each gate. They apply to the runs since, instead of those of the
    /// `nook.toml`.
    pub limits: Vec<GateLimit>,
    /// The risk of the changes, once every check of the last run has ended and
    /// none failed the task.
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
    /// Each time that somebody had the checks of the pull request run again, oldest first.
    #[serde(default)]
    pub ci_reruns: Vec<CiRerun>,
    /// Why Nook did not push the commit on its own, if it tried and failed.
    pub push_failed: Option<PushFailed>,
    /// Why the issue does not have the current state of the task, if Nook tried to write it
    /// there and failed. It tries again. Also why an issue that the task has left does not say
    /// so.
    pub issue_write_failed: Option<String>,
    /// The conflict that keeps newer changes of the earlier tasks out of the branch, if
    /// there is one. Only the daemon needs it, to plan a fix.
    #[serde(skip)]
    pub update_conflict: Option<Box<UpdateConflict>>,
    /// The state that says what may be done with the commit, if it is not that of the task, see
    /// [`Task::verdict_state`]. Only the daemon needs it, to plan a fix.
    #[serde(skip)]
    pub other_verdict: Option<TaskState>,
    /// The steps of every run that left something running, in the order in which they
    /// ended.
    pub left_running: Vec<LeftRunning>,
    /// The branches that only moved forward to what the remote has while a run lasted, from
    /// the first run on. They are no signal.
    pub pulled: Vec<RefChange>,
    /// What the setup made and Git does not ignore, which is left out of the commit.
    pub made_by_setup: Vec<MadeEntry>,
    /// What the worktree took on the disk when it was measured last. `None` if it was not yet, or if
    /// it is gone. Only the [scheduler](crate::scheduler::Scheduler::task_details) knows it.
    #[serde(default)]
    pub disk: Option<DiskUse>,
    /// Where the things are that Nook has moved out of the worktree to delete them, and then did
    /// not delete, because it could not tell whether somebody needs them. Nook never deletes them.
    /// They are in here until a person has moved them away or deleted them. Only the
    /// [scheduler](crate::scheduler::Scheduler::task_details) knows them.
    #[serde(default)]
    pub kept_output: Vec<PathBuf>,
    /// The logs that exist in every run, in the order the steps ran.
    pub logs: Vec<StepLog>,
    /// When the last gate of `logs` began, if it has not ended. Some file systems do not know
    /// it. `nook status --json` does not have it.
    #[serde(
        rename = "gate_runs_since_ms",
        default,
        with = "unix_millis::optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub gate_runs_since: Option<SystemTime>,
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

    /// How the issue on GitHub differs from what the task got, as long as that matters.
    #[must_use]
    pub fn about_issue(&self) -> Option<String> {
        let is_open = !self.task.state.is_closed();
        is_open.then(|| self.issue_change.describe()).flatten()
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
        (result.timeout == given.timeout).then_some(given.timeout)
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
            .map(|check| GateLimit {
                name: check.result.name.clone(),
                timeout: limit::suggested(check.result.timeout),
            })
            .collect()
    }
}

/// The commit at which a task branch started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedAt {
    pub commit: String,
    /// The tasks whose changes the commit has, because this one needs them.
    pub contains: Vec<TaskId>,
}

impl StartedAt {
    /// Says whose changes the task started with, such as `1f3c5a7 with the changes of task 1,
    /// task 2`, or `None` if it started at the base branch without needing any.
    #[must_use]
    pub fn describe(&self) -> Option<String> {
        let tasks: Vec<_> = self
            .contains
            .iter()
            .map(|id| format!("task {id}"))
            .collect();
        let commit = self.commit.get(..7).unwrap_or(&self.commit);
        (!tasks.is_empty()).then(|| format!("{commit} with the changes of {}", tasks.join(", ")))
    }
}

/// One run of the agent, which may still be waiting to start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReport {
    /// The run of the task, counted from 1.
    pub run: u32,
    /// The name of the agent.
    pub agent: String,
    /// The account with which the agent works, as it was called then. `None` for the one that
    /// every agent finds by itself, and until it starts.
    pub account: Option<AccountUsed>,
    /// Whether the agent has started, and is of a kind that can have several accounts. Without an
    /// `account`, it works with the one that it finds by itself then.
    pub has_account: bool,
    /// The repositories of the other projects of the [reach](TaskDetails::reach) as Nook found
    /// them for the agent. `None` for a task that reads only its own project, and until then.
    pub repositories: Option<ReposGiven>,
    /// Whether the task was resumed with this run, by the user, by an automatic retry, or by Nook
    /// after a usage limit, so that the agent was to go on in the conversation that it had.
    pub resumed: bool,
    /// What the user wrote, or `None` for an interactive or a resumed run without a prompt.
    pub prompt: Option<String>,
    /// The whole text that the agent got, once it was started with one.
    pub agent_prompt: Option<String>,
    /// What Nook added to the start of the agent because of its `kind`.
    pub added: AgentExtended,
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
    /// The ID of its last conversation, if Nook chose it or the agent told it.
    pub session: Option<String>,
    /// The operations that the agent told Nook about.
    pub operations: Operations,
    /// What became of the gates that run before the agent ends. `None` until it starts, and if
    /// the project has no such gate.
    pub gates_during: Option<GatesDuring>,
}

/// The operations that the agent told Nook about in one run. They are what the agent says,
/// so nothing about the task is decided from them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operations {
    /// Whether Nook hears of them, and if not, why.
    pub source: OperationsSource,
    /// How many Nook refused. It stays when the logs are deleted.
    pub refused: u32,
    /// The last ones that Nook refused, at most [`LAST_REFUSED`], in order. They stay too.
    pub last_refused: Vec<OperationRefused>,
    /// All of them, or `None` for an agent whose kind tells Nook nothing and if the file is
    /// gone.
    pub log: Option<OperationsLog>,
}

impl Operations {
    /// Notes one more that Nook refused.
    pub(crate) fn add_refused(&mut self, refused: OperationRefused) {
        self.refused += 1;
        self.last_refused.push(refused);
        if self.last_refused.len() > LAST_REFUSED {
            self.last_refused.remove(0);
        }
    }
}

/// How many refused operations of a run [`Operations::last_refused`] has at most, so that an
/// agent that tries the same again and again does not make the details long.
pub const LAST_REFUSED: usize = 20;

/// Whether Nook hears of the operations of an agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationsSource {
    /// The agent has not started.
    #[default]
    NotStarted,
    /// The agent has no `kind`, so Nook does not know how to ask it.
    NoKind,
    /// Agents of its kind have no hook that could tell.
    NoHook,
    /// The hook of the agent did not run: it ended and had said nothing.
    Unheard,
    /// The agent asks Nook before each operation.
    Hook,
}

/// The file with the operations of one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationsLog {
    /// How many are in the file.
    pub total: usize,
    /// Whether there were more than fit.
    pub is_cut: bool,
    /// The file, which [`operation::log::read`] reads.
    pub file: PathBuf,
}

impl AgentReport {
    /// What the account of the run was called when its agent started. `None` before that, and for
    /// an agent whose kind has no accounts.
    #[must_use]
    pub fn account_name(&self) -> Option<&str> {
        match &self.account {
            Some(account) => Some(account.name.as_str()),
            None => self.has_account.then_some(DEFAULT),
        }
    }

    /// A run whose agent has not started.
    pub(crate) fn new(run: u32, agent: String, prompt: Option<String>) -> Self {
        Self {
            run,
            agent,
            account: None,
            has_account: false,
            repositories: None,
            resumed: false,
            prompt,
            agent_prompt: None,
            added: AgentExtended::default(),
            fix: Vec::new(),
            last_message: None,
            note: None,
            issue: None,
            session: None,
            operations: Operations::default(),
            gates_during: None,
        }
    }

    /// What a person asked for in this run. `None` for a fix, because Nook writes most of its
    /// prompt, and if they wrote nothing, for example when they resumed the task.
    #[must_use]
    pub fn asked(&self) -> Option<&str> {
        self.prompt.as_deref().filter(|_| self.fix.is_empty())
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
    /// The command of the gate that ran, or `None` if the settings of the run have no such
    /// gate. Only the daemon knows it.
    #[serde(skip)]
    pub command: Option<String>,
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

/// What still ran when a step had ended. Nook did not stop it, and does not look again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftRunning {
    /// The step, as in [`StepLog`].
    pub step: String,
    /// The run that the step belongs to, counted from 1.
    pub run: u32,
    /// What a person calls the step, as in [`StepLog`].
    pub name: String,
    /// The processes. Empty if Nook could not find out which ones.
    pub processes: Vec<LeftProcess>,
}

impl LeftRunning {
    /// Adds this to `steps`, which has one entry for each step. Two setups of one run are one
    /// step, and so are two teardowns.
    pub(crate) fn add_to(self, steps: &mut Vec<Self>) {
        match steps.iter_mut().find(|earlier| earlier.step == self.step) {
            Some(earlier) => earlier.processes.extend(self.processes),
            None => steps.push(self),
        }
    }
}

/// Where the output of one step of a task is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLog {
    /// `setup`, `agent`, or `check-<number>` in the first run, and the same after
    /// `run-<run>/` in a later one. If a restarted daemon ran the checks of the run again,
    /// theirs is `pass-<pass>/check-<number>`. Unique among the steps of the task.
    pub step: String,
    /// The run that the step belongs to, counted from 1.
    pub run: u32,
    /// What a person calls the step: the name of the check, `setup`, or `agent`.
    /// The same as `step` for a check whose log is there before its start was recorded.
    pub name: String,
    /// Whether the step has ended, so that its files no longer change.
    pub ended: bool,
    /// The file that holds the standard output.
    pub stdout: PathBuf,
    /// The file that holds the standard error.
    pub stderr: PathBuf,
}

impl StepLog {
    /// Whether the step is a gate.
    #[must_use]
    pub fn is_gate(&self) -> bool {
        let step = self.step.rsplit('/').next();
        !matches!(step, Some("setup" | "agent" | "teardown"))
    }
}

/// Reads the details of task `id`, whose log directory is `logs`.
///
/// # Errors
///
/// Returns [`Error::TaskNotFound`] if there is no such task. Also fails as
/// [`EventStore::events`] does.
pub(crate) fn details(store: &EventStore, logs: &Path, id: TaskId) -> Result<TaskDetails, Error> {
    Ok(details_and(store, logs, id, |_, _| ())?.0)
}

/// Like [`details`], with what `also` finds out from the task and its history as they were read
/// for that.
///
/// # Errors
///
/// Fails as [`details`] does.
pub(crate) fn details_and<T>(
    store: &EventStore,
    logs: &Path,
    id: TaskId,
    also: impl FnOnce(&Task, &History) -> T,
) -> Result<(TaskDetails, T), Error> {
    // Read before the events, so that a task that ends meanwhile is never
    // reported as ended without its last results.
    let task = store.task(id)?;
    let history = store.history(id)?;
    let reports = store.issue_reports_of(id)?;
    let number = task.issue_number();
    let problems = reports.iter().filter_map(|it| it.describe_problem(number));
    let problems: Vec<_> = problems.collect();
    let also = also(&task, &history);
    let details = TaskDetails {
        issue_write_failed: (!problems.is_empty()).then(|| problems.join("; ")),
        ..describe(task, logs, history)
    };
    Ok((details, also))
}

/// Describes `task`, whose log directory is `logs`. `history` ends with its state. Only
/// [`details`] says whether its issue could be written to, and only the
/// [scheduler](crate::scheduler::Scheduler::task_details) whether it can be resumed.
pub(crate) fn describe(task: Task, logs: &Path, history: History) -> TaskDetails {
    let (runs, interactive) = (history.run(), history.talks());
    let began_again = history.began_again();
    let dir = logs;
    let (unfinished_checks, logs) = by_run(&history, dir, &task);
    let mut agent_runs = history.agent_runs;
    for report in &mut agent_runs {
        report.operations.log = operations(&task_log::run_dir(dir, report.run));
    }
    // The log of a run in which the user talked to the agent holds what its terminal showed.
    let talks: Vec<u32> = { (1..).zip(&history.runs) }
        .filter_map(|(number, run)| run.talks.then_some(number))
        .collect();
    for report in { agent_runs.iter_mut() }.filter(|report| !talks.contains(&report.run)) {
        report.last_message = last_message(report.run, &logs);
    }
    let last = agent_runs.last().cloned();
    let (agent, prompt, agent_prompt) = last.map_or((None, None, None), |last| {
        (Some(last.agent), last.prompt, last.agent_prompt)
    });
    let pulled = history.runs.iter().flat_map(Run::pulled).collect();
    let found = history.found;
    TaskDetails {
        began_again,
        worktree: task.worktree.clone(),
        pull_request: task.pull_request.clone(),
        pull_request_status: task.pull_request_status.clone(),
        pull_request_unreachable: task.pull_request_unreachable.clone(),
        ci_reruns: history.ci_reruns,
        push_failed: task.push_failed.clone(),
        issue_write_failed: None,
        update_conflict: task.update_conflict.clone(),
        other_verdict: Some(task.verdict_state()).filter(|&state| state != task.state),
        issue: task.issue.clone(),
        issue_change: task.issue_change.clone(),
        runs,
        back_in_run: history.back_in_run,
        settled_in_run: (found.run != runs).then_some(found.run),
        cannot_resume: None,
        if_resumed: None,
        reach: task.reach.clone(),
        task: task.into(),
        agent,
        interactive,
        prompt,
        scope: history.scope,
        agent_prompt,
        agent_runs,
        asked: history.asked,
        start: history.base_commit.map(|commit| StartedAt {
            commit,
            contains: history.contains,
        }),
        commit: found.commit,
        checks: history.checks,
        unfinished_checks,
        limits: history.limits,
        risk: found.risk,
        signals: found.signals,
        decision: found.decision,
        diff: found.diff,
        left_running: history.left_running,
        pulled,
        made_by_setup: { history.placed.and_then(|placed| placed.made) }
            .map_or_default(|made| made.entries),
        disk: None,
        kept_output: Vec::new(),
        gate_runs_since: gate_runs_since(&logs),
        logs,
    }
}

/// When the last gate of `logs` began, if it has not ended. Its log is created right before it
/// starts.
fn gate_runs_since(logs: &[StepLog]) -> Option<SystemTime> {
    let log = logs.iter().rfind(|log| !log.ended && log.is_gate())?;
    let file = fs::metadata(&log.stdout).ok()?;
    file.created().ok()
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

/// The operations in `logs`, the directory of one run, if the file with them is there.
fn operations(logs: &Path) -> Option<OperationsLog> {
    let file = operation::log::path(logs);
    match operation::log::count(&file) {
        Ok((total, is_cut)) => Some(OperationsLog {
            total,
            is_cut,
            file,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::error!(path = %file.display(), %error, "could not read the operations");
            None
        }
    }
}

/// The checks without a result and the logs of every run of `task`, whose log directory is
/// `logs`.
fn by_run(history: &History, logs: &Path, task: &Task) -> (Vec<UnfinishedCheck>, Vec<StepLog>) {
    let (mut all_unfinished, mut all_logs) = (Vec::new(), Vec::new());
    for (number, run) in (1..).zip(&history.runs) {
        let ended = history.checks.iter().filter(|check| check.run == number);
        let ended: Vec<_> = ended.map(|check| &check.result).collect();
        // Only the last run can still be going on.
        let current = (number == history.run()).then_some(task);
        let dir = task_log::run_dir(logs, number);
        let checks = run.check_logs(&dir);
        let mut files = task_log::existing(&dir);
        if checks != dir {
            // The logs of the checks that were interrupted stay, but say nothing about these.
            files.retain(|log| !matches!(log.step, Step::Check(_)));
            let at = files.iter().position(|log| log.step == Step::Teardown);
            let at = at.unwrap_or(files.len());
            files.splice(at..at, task_log::existing(&checks));
        }
        all_unfinished.extend(unfinished_checks(number, run, &ended, &files, current));
        let state = current.map(|task| task.state);
        // In a recheck and a conversation, the setup can run in the state of the next step.
        let is_set_up = run.is_set_up || files.iter().any(|files| files.step != Step::Setup);
        let files = files.into_iter();
        let logs = files.map(|files| step_log(files, number, run, &ended, is_set_up, state));
        all_logs.extend(logs);
    }
    (all_unfinished, all_logs)
}

/// The planned checks of `run`, the `number`th, that have no result. `ended` are those of
/// the others, `files` its logs, and `current` is the task if the run is the last one, and
/// `None` if it is over.
fn unfinished_checks(
    number: u32,
    run: &Run,
    ended: &[&CheckResult],
    files: &[LogFiles],
    current: Option<&Task>,
) -> Vec<UnfinishedCheck> {
    let is_over = current.is_none_or(|task| task.state.is_finished());
    let waiting = current.and_then(|task| task.waiting_check.as_ref());
    let waiting = waiting.and_then(|waiting| usize::try_from(waiting.number).ok());
    let has_failed = ended
        .iter()
        .any(|check| check.on_fail == OnFail::Fail && check.outcome != CheckOutcome::Passed);
    let next = ended.len() + 1;
    let state_of = |position: usize, on_fail: OnFail| {
        // A log can be newer than the events.
        let has_started = (position == next && run.running.is_some())
            || files.iter().any(|log| log.step == Step::Check(position));
        match (has_started, is_over) {
            (true, true) => UnfinishedState::Stopped,
            (true, false) => UnfinishedState::Running,
            (false, true) => UnfinishedState::DidNotRun,
            (false, false) if waiting == Some(position) => UnfinishedState::Waiting,
            (false, false) if has_failed && on_fail == OnFail::Review => UnfinishedState::DidNotRun,
            (false, false) => UnfinishedState::ToCome,
        }
    };
    let planned = (1..).zip(&run.planned).skip(ended.len());
    planned
        .map(|(position, check)| UnfinishedCheck {
            step: task_log::step_id(number, &run.check_step(position)),
            run: number,
            name: check.name.clone(),
            state: state_of(position, check.on_fail),
        })
        .collect()
}

/// Describes the log `files` of a step of `run`, the `number`th. `ended` are the results of
/// its checks, `is_set_up` says whether something came after its setup, and `state` is the
/// state of the task if the run is the last one, and `None` if it is over.
fn step_log(
    files: LogFiles,
    number: u32,
    run: &Run,
    ended: &[&CheckResult],
    is_set_up: bool,
    state: Option<TaskState>,
) -> StepLog {
    use TaskState::{Preparing, Running, Verifying};

    let LogFiles {
        step,
        stdout,
        stderr,
    } = files;
    // A log can be newer than `state`, so a step has ended only if the task is
    // past it, not merely somewhere else.
    let past = |active: &[TaskState]| {
        state.is_none_or(|state| !state.is_pending() && !active.contains(&state))
    };
    let (name, ended) = match step {
        Step::Setup => (
            Some("setup"),
            is_set_up || past(&[Preparing, Running, Verifying]),
        ),
        Step::Agent => (Some("agent"), past(&[Preparing, Running])),
        Step::Check(position) => {
            let is_next = position == ended.len() + 1;
            let ended = ended.get(position - 1).map(|check| &*check.name);
            (
                ended.or(run.running.as_deref().filter(|_| is_next)),
                ended.is_some() || past(&[Preparing, Running, Verifying]),
            )
        }
        // The task is closed right after it.
        Step::Teardown => (Some("teardown"), state.is_none_or(TaskState::is_closed)),
    };
    let step = match step {
        Step::Check(position) => run.check_step(position),
        Step::Setup | Step::Agent | Step::Teardown => step.id(),
    };
    let step = task_log::step_id(number, &step);
    StepLog {
        name: name.map_or_else(|| step.clone(), str::to_owned),
        run: number,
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
    use std::slice;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::TempHome;

    use super::UnfinishedState::{self, DidNotRun, Running, Stopped, ToCome, Waiting};
    use super::{OperationsLog, StartedAt, TaskDetails, details};
    use crate::activity::Activity;
    use crate::config::OnFail::{self, Fail, Review};
    use crate::config::RiskLevel;
    use crate::event::{
        AgentNote, CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned,
        CommitRecorded, Decider, Decision, DiffSummary, IssueOpened, LeftProcess, NoteIssue,
        OtherTask, PlannedCheck, ProcessesLeft, RefChange, RefsChanged, Retry, Risk, Signal,
        SignalKind, SignalsFound, StateChanged, TaskCreated, Verdict, WaitsFor,
    };
    use crate::fix::{self, Fault};
    use crate::logging::logged;
    use crate::operation;
    use crate::paths::NookDir;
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
            let created = TaskCreated {
                agent: Some("plain".to_owned()),
                ..created.unwrap()
            };
            let task = store.create_task(|_| created).unwrap();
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
                timeout: Duration::from_secs(60),
                taken_from: None,
                went_on: false,
            };
            self.store.record_check(self.task.id, result).unwrap();
        }

        fn write_logs(&self, run: u32, number: u32) {
            // Where the checks that run now write them.
            let history = self.store.history(self.task.id).unwrap();
            let dir = if run == history.run() {
                history.check_logs(&self.logs)
            } else {
                task_log::run_dir(&self.logs, run)
            };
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
                    interactive,
                    fix: Vec::new(),
                }),
                ..change.unwrap()
            };
            self.task = self.store.change_state(self.task.id, change).unwrap();
        }

        /// Ends a conversation in which nothing happened.
        fn go_back(&mut self) {
            let stop = self.store.history(self.task.id).unwrap().stopped.unwrap();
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

    /// The conversation of the first agent was gone, so what the second one leaves is compared with
    /// its own start.
    #[test]
    fn what_was_pulled_since_each_start_of_a_run_is_there_once() {
        let moved = |name: &str, old: &str, new: &str| RefChange {
            name: name.to_owned(),
            old: Some(old.to_owned()),
            new: Some(new.to_owned()),
        };
        let mut fixture = Fixture::new();
        let mut find = |changes: &[&RefChange], pulled: &[&RefChange]| {
            let found = RefsChanged {
                changes: changes.iter().copied().cloned().collect(),
                pulled: pulled.iter().copied().cloned().collect(),
                ..RefsChanged::default()
            };
            let recorded = fixture.store.record_refs_changed(fixture.task.id, found);
            recorded.unwrap();
            fixture.details().pulled
        };
        let (main, develop) = (moved("main", "a", "b"), moved("develop", "a", "b"));
        assert_eq!(find(&[], &[&main]), slice::from_ref(&main));
        assert_eq!(find(&[], &[&develop]), [main.clone(), develop]);

        // Both were pulled once more while the checks ran.
        let (further, again) = (moved("develop", "a", "c"), moved("main", "b", "c"));
        let all = [main.clone(), further.clone(), again.clone()];
        assert_eq!(find(&[], &[&further, &again]), all);

        // A commit on top of a pull is a signal instead.
        let committed = moved("develop", "a", "d");
        assert_eq!(find(&[&committed], &[&again]), [main, again]);
    }

    #[test]
    fn a_setup_that_runs_again_has_ended_only_once_its_run_has_gone_on() {
        let mut fixture = Fixture::new();
        let write_setup = |fixture: &Fixture, run| {
            let dir = task_log::run_dir(&fixture.logs, run);
            fs::create_dir_all(&dir).unwrap();
            for stream in ["stdout", "stderr"] {
                fs::write(dir.join(format!("setup.{stream}")), "").unwrap();
            }
        };
        let setup_ended = |fixture: &Fixture| {
            let mut logs = fixture.details().logs.into_iter();
            logs.rfind(|log| log.name == "setup").unwrap().ended
        };
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::AgentSucceeded);
        fixture.change(Trigger::CheckFailed);

        fixture.change(Trigger::Recheck);
        write_setup(&fixture, 2);
        assert!(!setup_ended(&fixture), "it runs in a recheck");
        fixture.plan(&[("test", Fail)]);
        assert!(setup_ended(&fixture), "the checks come next");
        fixture.change(Trigger::ChecksRestarted);
        assert!(setup_ended(&fixture), "only the checks begin again");
        fixture.change(Trigger::CheckFailed);

        fixture.change(Trigger::Recheck);
        write_setup(&fixture, 3);
        fixture.change(Trigger::ChecksRestarted);
        assert!(!setup_ended(&fixture), "it was interrupted and runs again");
        fixture.change(Trigger::CheckFailed);

        fixture.retry(Trigger::Talk, TaskState::Running, true);
        write_setup(&fixture, 4);
        assert!(!setup_ended(&fixture), "it runs before a conversation");
        fixture.agent_says(4, "");
        assert!(setup_ended(&fixture), "the agent runs");
        fixture.change(Trigger::AgentFailed);

        fixture.change(Trigger::Recheck);
        write_setup(&fixture, 5);
        fixture.change(Trigger::CheckFailed);
        assert!(setup_ended(&fixture), "it failed");
    }

    #[test]
    fn a_gate_runs_since_its_log_was_created() {
        let mut fixture = Fixture::new();
        fixture.change(Trigger::PreparationSucceeded);
        fixture.agent_says(1, "");
        assert_eq!(fixture.details().gate_runs_since, None, "the agent runs");
        fixture.change(Trigger::AgentSucceeded);
        fixture.check(1, 1, "fmt", Some(CheckOutcome::Passed));
        assert_eq!(fixture.details().gate_runs_since, None, "it has ended");

        fixture.check(1, 2, "test", None);
        let file = fs::metadata(fixture.logs.join("check-2.stdout")).unwrap();
        assert_eq!(fixture.details().gate_runs_since, file.created().ok());
    }

    #[test]
    fn checks_that_a_restarted_daemon_runs_again_start_clean_and_have_logs_of_their_own() {
        use CheckOutcome::{Failed, Passed};

        for run in [1, 2] {
            let mut fixture = Fixture::new();
            fixture.change(Trigger::PreparationSucceeded);
            fixture.agent_says(1, "done");
            fixture.change(Trigger::AgentSucceeded);
            let in_run = |step: &str| task_log::step_id(run, step);
            if run == 2 {
                fixture.change(Trigger::CheckFailed);
                fixture.change(Trigger::Recheck);
            }
            fixture.plan(&[("lint", Fail), ("test", Fail), ("mutants", Review)]);
            fixture.check(run, 1, "lint", Some(Failed));
            fixture.check(run, 2, "test", None);
            fixture.signal("from the interrupted checks");
            let left = |step: &str| ProcessesLeft {
                step: step.to_owned(),
                processes: Vec::new(),
            };
            let id = fixture.task.id;
            fixture
                .store
                .record_processes_left(id, left("check-2"))
                .unwrap();

            fixture.change(Trigger::ChecksRestarted);
            let agent = ("agent", 1, "agent", true);
            let details = fixture.details();
            assert_eq!(details.checks, []);
            assert_eq!(details.unfinished_checks, []);
            assert_eq!(details.signals, []);
            assert_eq!(logs(&details), [agent]);
            assert_eq!(details.runs, run);

            // The settings can have changed, and the first check passes now.
            fixture.plan(&[("lint", Fail), ("test", Fail)]);
            fixture.check(run, 1, "lint", Some(Passed));
            let (first, second) = (in_run("pass-2/check-1"), in_run("pass-2/check-2"));
            let details = fixture.details();
            let steps: Vec<_> = details.checks.iter().map(|check| &check.step).collect();
            assert_eq!(steps, [&first]);
            let unfinished: Vec<_> = { details.unfinished_checks.iter() }
                .map(|check| (&*check.step, &*check.name, check.state))
                .collect();
            assert_eq!(unfinished, [(&*second, "test", ToCome)]);
            assert_eq!(logs(&details), [agent, (&*first, run, "lint", true)]);
            let log = details.logs.last().unwrap();
            let run_dir = task_log::run_dir(&fixture.logs, run);
            assert_eq!(log.stdout, run_dir.join("pass-2/check-1.stdout"));

            fixture.starts(2, "test");
            fixture
                .store
                .record_processes_left(id, left("check-2"))
                .unwrap();
            fixture.ends("test", Fail, Failed);
            fixture.write_logs(run, 2);
            // Those of the interrupted checks are still there.
            assert!(run_dir.join("check-2.stdout").exists());
            fs::write(run_dir.join("teardown.stdout"), "").unwrap();
            fixture.change(Trigger::CheckFailed);
            let details = fixture.details();
            assert_eq!(
                logs(&details),
                [
                    agent,
                    (&*first, run, "lint", true),
                    (&*second, run, "test", true),
                    (&*in_run("teardown"), run, "teardown", false),
                ]
            );
            let left: Vec<_> = details.left_running.iter().map(|left| &left.step).collect();
            assert_eq!(left, [&in_run("check-2"), &second]);
            // Only the gate that failed in the last pass is to be fixed.
            let gate = Fault::GateNotPassed {
                name: "test".to_owned(),
            };
            assert_eq!(fix::plan(&details, 0, 0).unwrap().faults(), [gate]);
        }
    }

    #[test]
    fn a_teardown_has_ended_once_the_task_is_closed_and_is_not_the_check_that_was_interrupted() {
        let mut fixture = Fixture::new();
        fixture.change(Trigger::PreparationSucceeded);
        fixture.change(Trigger::AgentSucceeded);
        fixture.starts(1, "test");
        fixture.change(Trigger::DaemonCrashed);
        fs::create_dir_all(&fixture.logs).unwrap();
        for stream in ["stdout", "stderr"] {
            fs::write(fixture.logs.join(format!("teardown.{stream}")), "").unwrap();
        }
        let left = ProcessesLeft {
            step: "teardown".to_owned(),
            processes: Vec::new(),
        };
        let recorded = fixture.store.record_processes_left(fixture.task.id, left);
        recorded.unwrap();

        let details = fixture.details();
        assert_eq!(logs(&details), [("teardown", 1, "teardown", false)]);
        assert_eq!(details.left_running[0].name, "teardown");

        fixture.change(Trigger::Drop);
        let details = fixture.details();
        assert_eq!(logs(&details), [("teardown", 1, "teardown", true)]);
    }

    /// Two setups can run in one run, with one log.
    #[test]
    fn what_a_step_left_running_is_one_entry_also_if_it_was_recorded_twice() {
        let mut fixture = Fixture::new();
        let left = |fixture: &mut Fixture, pid| {
            let process = LeftProcess {
                pid,
                command: "server".to_owned(),
                started: None,
            };
            let left = ProcessesLeft {
                step: "setup".to_owned(),
                processes: vec![process],
            };
            let recorded = fixture.store.record_processes_left(fixture.task.id, left);
            recorded.unwrap();
        };
        left(&mut fixture, 41);
        left(&mut fixture, 42);
        fixture.change(Trigger::PreparationFailed);
        fixture.retry(Trigger::Retry, TaskState::Preparing, false);
        left(&mut fixture, 43);

        let entries = fixture.details().left_running.into_iter();
        let entries: Vec<_> = entries
            .map(|left| {
                let ids: Vec<_> = left.processes.iter().map(|process| process.pid).collect();
                (left.step, ids)
            })
            .collect();
        let expected = [("setup", vec![41, 42]), ("run-2/setup", vec![43])];
        assert_eq!(entries, expected.map(|(step, ids)| (step.to_owned(), ids)));
    }

    #[test]
    fn a_start_names_the_tasks_whose_changes_it_has_if_there_are_any() {
        let described = |contains: &[u64]| {
            let contains = contains.iter().map(|&id| TaskId::new(id).unwrap());
            let start = StartedAt {
                commit: "1f3c5a7d9b".to_owned(),
                contains: contains.collect(),
            };
            start.describe()
        };
        assert_eq!(described(&[]), None);
        let both = "1f3c5a7 with the changes of task 1, task 2";
        assert_eq!(described(&[1, 2]).as_deref(), Some(both));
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
            before_sent_back: false,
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
    fn a_run_has_its_operations_if_their_file_is_there_and_the_log_tells_if_it_is_unreadable() {
        let fixture = Fixture::new();
        let operations = || logged(|| fixture.details().agent_runs.remove(0).operations.log);
        let file = operation::log::path(&task_log::run_dir(&fixture.logs, 1));
        // An agent without a hook has no such file, and nothing is wrong with that.
        assert_eq!(operations(), (None, String::new()));

        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let line = r#"{"type":"operation","run":1,"number":2,"at_ms":7,"call":null,"operation":{"kind":"command","command":"ls"},"answer":"allow"}"#;
        let cut = r#"{"type":"cut","message":"more was left out"}"#;
        fs::write(&file, format!("{line}\n{line}\n{cut}\n")).unwrap();
        let log = OperationsLog {
            total: 2,
            is_cut: true,
            file: file.clone(),
        };
        assert_eq!(operations(), (Some(log), String::new()));

        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        let (log, text) = operations();
        assert_eq!(log, None);
        assert!(text.contains("could not read the operations"), "{text}");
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
        // The runs of this fixture record no settings, and so no names of checks.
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
            last_operation: None,
            waits_for_user,
        };
        let mut fixture = Fixture::new();
        let told = |fixture: &Fixture, now| {
            let mut task = fixture.store.task(fixture.task.id).unwrap();
            task.tell(now);
            task
        };
        let preparing = told(&fixture, Some(activity(true)));
        assert_eq!(preparing.activity, None);
        fixture.change(Trigger::PreparationSucceeded);
        let running = told(&fixture, Some(activity(true)));
        assert!(running.waits_for_user());
        let after = |seconds| activity(true).quiet_for(printed + Duration::from_secs(seconds));
        assert_eq!(
            (after(59), after(60)),
            (None, Some(Duration::from_secs(60)))
        );
        assert!(!told(&fixture, Some(activity(false))).waits_for_user());
        assert!(!told(&fixture, None).waits_for_user());

        fixture.change(Trigger::AgentSucceeded);
        assert_eq!(told(&fixture, Some(activity(false))).activity, None);
        fixture.starts(1, "test");
        let checking = told(&fixture, Some(activity(false)));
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
            waits_for: WaitsFor::Task(OtherTask {
                project: None,
                task: TaskId::new(19),
            }),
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
