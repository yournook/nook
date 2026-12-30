//! What `nook status` tells about a task.
//!
//! The types here are part of the wire format of [`crate::protocol`], and
//! `nook status --json` prints them as they are. `docs/status-json.md`
//! describes that output, so a change here has to update it.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::account::DEFAULT;
use crate::activity::Activity;
use crate::by_hand::{ByHand, NewCommit, WorktreeNow};
use crate::cause::NeedsYou;
use crate::dependency::{Blocker, Holder};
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
use crate::note::LastMessage;
use crate::pattern::PathPattern;
use crate::pull_request::{self, Problem, PullRequestStatus, PullRequestUnreachable, Readiness};
use crate::queue::{Priority, Turn};
use crate::requests::AskedPart;
pub use crate::resume::IfResumed;
use crate::task::{Task, TaskId, TaskState};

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
    /// What the user has to know about what it is built on: the earlier tasks, or the base branch.
    /// See [`Task::about_earlier`].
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
    /// What its branch has besides what Nook recorded, see [`Task::by_hand`].
    #[serde(default)]
    pub by_hand: Option<Box<ByHand>>,
    /// Why it needs a person, and what helps. `None` if it needs nobody. Only
    /// `Scheduler::tasks` and `Scheduler::task_details` know it.
    #[serde(default)]
    pub needs_you: Option<Box<NeedsYou>>,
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
            by_hand: task.by_hand,
            needs_you: None,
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
    /// The commits that a person added to the branch and with which a run went on, and those of
    /// which Nook cannot tell who made them, in the order in which it found them. It knows of no other
    /// commit that is not from the agent.
    #[serde(default)]
    pub commits_by_hand: Vec<NewCommit>,
    /// Whether the commits of the task can also have some of the base branch: a run went on with
    /// those that came without a merge commit, for example with a rebase. Nothing says which ones.
    #[serde(default)]
    pub has_base_commits: bool,
    /// What is not committed in the worktree now, and what else keeps commits from being taken
    /// over. `None` if there is nothing to say. Only the
    /// scheduler looks.
    #[serde(default)]
    pub worktree_now: Option<WorktreeNow>,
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
    /// How many times the task stopped, as its [history](crate::timeline) shows it, so that a
    /// client can say so without asking for that. A task that never stopped can have entries, too.
    #[serde(default)]
    pub stops: u32,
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
    /// Why Nook did not push the commit on its own, if it tried and failed.
    pub push_failed: Option<PushFailed>,
    /// Why the issue does not have the current state of the task, if Nook tried to write it
    /// there and failed. It tries again. Also why an issue that the task has left does not say
    /// so.
    pub issue_write_failed: Option<String>,
    /// The conflict that keeps newer changes of the earlier tasks or of the base branch out of
    /// the branch, if there is one. Only the daemon needs it, to plan a fix.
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
    /// Where the things are that Nook has moved out of the worktree to delete them, and then did
    /// not delete, because it could not tell whether somebody needs them. Nook never deletes them.
    /// They are in here until a person has moved them away or deleted them. Only the
    /// scheduler knows them.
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

    /// Takes in what a resume does now, or why it is not possible.
    pub fn take_resume(&mut self, if_resumed: Result<IfResumed, String>) {
        match if_resumed {
            Ok(does) => self.if_resumed = Some(does),
            Err(why) => self.cannot_resume = Some(why),
        }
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
        did_not_finish(&self.checks, self.checked_run())
    }
}

/// What [`TaskDetails::did_not_finish`] says about those of `checks` that belong to `run`.
#[must_use]
pub fn did_not_finish(checks: &[CheckReport], run: u32) -> Vec<GateLimit> {
    let checks = checks.iter().filter(|check| check.run == run);
    let timed_out = checks.filter(|check| check.result.outcome == CheckOutcome::TimedOut);
    timed_out
        .map(|check| GateLimit {
            name: check.result.name.clone(),
            timeout: limit::suggested(check.result.timeout),
        })
        .collect()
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
    pub fn add_refused(&mut self, refused: OperationRefused) {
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
    /// The file, which [`operation::log::read`](crate::operation::log::read) reads.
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
    #[must_use]
    pub fn new(run: u32, agent: String, prompt: Option<String>) -> Self {
        Self {
            run,
            agent,
            account: None,
            has_account: false,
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
    /// step, and so are two teardowns. A daemon that was killed while it started can have recorded
    /// the same processes as the next one.
    pub fn add_to(self, steps: &mut Vec<Self>) {
        match steps.iter_mut().find(|earlier| earlier.step == self.step) {
            Some(earlier) => {
                for process in self.processes {
                    if !earlier.processes.contains(&process) {
                        earlier.processes.push(process);
                    }
                }
            }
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

#[cfg(test)]
mod tests;
