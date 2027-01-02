//! The types here are part of the wire format of [`crate::protocol`], and `nook status --json`
//! prints them as they are. A change here has to update `docs/status-json.md`.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_words::{list, say};
use serde::{Deserialize, Serialize};

use crate::account::DEFAULT;
use crate::activity::Activity;
use crate::base::{SettingsFrom, StartedBase};
use crate::by_hand::{ByHand, NewCommit, WorktreeNow};
use crate::cause::NeedsYou;
use crate::dependency::{Blocker, Holder};
use crate::event::{
    AccountUsed, AgentExtended, AgentNote, CheckOutcome, CheckResult, CheckWaiting, Decision,
    DiffSummary, IssueChange, LeftProcess, MadeEntry, NoteIssue, OperationRefused, PullRequest,
    PushFailed, RefChange, Risk, Signal, UpdateConflict, unix_millis,
};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::{self, GateLimit};
use crate::next_start::StartReport;
use crate::note::LastMessage;
use crate::open_terminal;
use crate::pattern::PathPattern;
use crate::pull_request::{
    self, MergeReport, Problem, PullRequestStatus, PullRequestUnreachable, Readiness,
};
use crate::purpose::Purpose;
use crate::queue::{Priority, Turn};
use crate::requests::AskedPart;
pub use crate::resume::IfResumed;
use crate::task::{Task, TaskId, TaskState};
use crate::tokens::Tokens;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskReport {
    pub id: TaskId,
    pub branch: String,
    pub state: TaskState,
    pub reason: String,
    /// The check of a Verifying task that waits for that of another task, if one does.
    pub waiting_check: Option<Box<CheckWaiting>>,
    /// The tasks that a Waiting task needs and that are not done, with their states as they are
    /// now.
    pub held_back_by: Vec<Holder>,
    /// See [`Task::blocked_by`].
    pub blocked_by: Vec<Blocker>,
    /// See [`Task::about_earlier`].
    pub about_earlier: Option<String>,
    pub priority: Priority,
    /// `None` if the task is neither Waiting nor Queued.
    pub turn: Option<Box<Turn>>,
    /// `None` if no agent and no check runs.
    pub activity: Option<Activity>,
    #[serde(flatten)]
    pub starts: Box<StartReport>,
    /// See [`Task::by_hand`].
    #[serde(default)]
    pub by_hand: Option<Box<ByHand>>,
    /// See [`Task::has_terminal`].
    #[serde(default)]
    pub has_terminal: bool,
    /// `None` if it needs nobody. Only `Scheduler::tasks` and `Scheduler::task_details` know it.
    #[serde(default)]
    pub needs_you: Option<Box<NeedsYou>>,
    /// The sum of all its agents so far. `None` if none has started.
    #[serde(default)]
    pub tokens: Option<Box<Tokens>>,
    #[serde(flatten)]
    pub merge: Box<MergeReport>,
}

impl From<Task> for TaskReport {
    fn from(task: Task) -> Self {
        Self {
            about_earlier: task.about_earlier(),
            merge: Box::new(MergeReport::of(&task)),
            starts: Box::new(StartReport::of(&task)),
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
            has_terminal: task.has_terminal,
            needs_you: None,
            tokens: task.tokens.sum().map(Box::new),
        }
    }
}

impl TaskReport {
    /// See [`Task::before_the_reason`].
    #[must_use]
    pub fn before_the_reason(&self) -> Option<String> {
        open_terminal::before_the_reason(self.by_hand.as_deref(), self.has_terminal)
    }
}

/// A task with everything that was recorded about its result so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetails {
    #[serde(flatten)]
    pub task: TaskReport,
    /// It exists only while the task has a worktree.
    pub worktree: PathBuf,
    pub agent: Option<String>,
    pub interactive: bool,
    /// That of the last run, or `None` for an interactive or a resumed run without a prompt.
    pub prompt: Option<String>,
    /// With its text as the agent gets it.
    pub issue: Option<Issue>,
    /// What became of it on GitHub since, if Nook follows it.
    pub issue_change: IssueChange,
    /// Empty if the user gave no scope.
    pub scope: Vec<PathPattern>,
    /// The whole text that the agent got in its last run.
    pub agent_prompt: Option<String>,
    /// In order. A recheck has none. The fields above are those of the last one.
    pub agent_runs: Vec<AgentReport>,
    /// In the order in which it was added. What Nook wrote for a fix is not in it.
    #[serde(default)]
    pub asked: Vec<AskedPart>,
    pub start: Option<StartedAt>,
    /// Which `nook.toml` of the repository the last run has, if that is not the same here and on
    /// GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_from: Option<SettingsFrom>,
    /// The one to verify, once the agent has ended. A retry starts without one.
    pub commit: Option<String>,
    /// Those that a person added and with which a run went on, and those of which Nook cannot tell
    /// who made them, in the order in which it found them. It knows of no other commit that is not
    /// from the agent.
    #[serde(default)]
    pub commits_by_hand: Vec<NewCommit>,
    /// A run went on with commits that came without a merge commit, for example with a rebase, so
    /// some can be of the base branch. Nothing says which ones.
    #[serde(default)]
    pub has_base_commits: bool,
    /// What is not committed now, and what else keeps commits from being taken over. Only the
    /// scheduler looks.
    #[serde(default)]
    pub worktree_now: Option<WorktreeNow>,
    pub runs: u32,
    /// The run that the state is from, if every later one was a conversation in which nothing
    /// happened.
    pub back_in_run: Option<u32>,
    /// The run that the state is from, if the agent of every later one changed nothing. `nook
    /// status --json` does not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_in_run: Option<u32>,
    /// Why Nook began the last run by itself, and then its checks again, as far as it did.
    #[serde(default)]
    pub began_again: Vec<String>,
    /// As its [history](crate::timeline) shows it. A task that never stopped can have entries, too.
    #[serde(default)]
    pub stops: u32,
    /// `None` if it can. Nook looks for the record of the conversation each time.
    pub cannot_resume: Option<String>,
    /// What a resume without a text does now. `nook status --json` does not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_resumed: Option<IfResumed>,
    /// Those that have ended in every run, in the order they ran.
    pub checks: Vec<CheckReport>,
    /// Those without a result in every run, in the order they run, which is after `checks`. A run
    /// has none until its checks begin.
    pub unfinished_checks: Vec<UnfinishedCheck>,
    /// The last one that the user gave each gate that did not finish. They apply to the runs since,
    /// instead of those of the `nook.toml`.
    pub limits: Vec<GateLimit>,
    /// Known once every check of the last run has ended and none failed the task.
    pub risk: Option<Risk>,
    /// As found in the last run, in order. They stay when the person has decided.
    pub signals: Vec<Signal>,
    /// A retry starts without one.
    pub decision: Option<Decision>,
    /// The changes of all runs against the base, once the agent has ended. A retry starts without
    /// it.
    pub diff: Option<DiffSummary>,
    /// It stays when the task runs again.
    pub pull_request: Option<PullRequest>,
    pub pull_request_status: Option<PullRequestStatus>,
    /// If GitHub does not answer anymore.
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// If Nook tried to push on its own and failed.
    pub push_failed: Option<PushFailed>,
    /// Why the issue does not have the current state of the task. Nook tries again.
    pub issue_write_failed: Option<String>,
    /// It keeps newer changes of the earlier tasks or of the base branch out of the branch. Only
    /// the daemon needs it, to plan a fix.
    #[serde(skip)]
    pub update_conflict: Option<Box<UpdateConflict>>,
    /// If it is not the state of the task, see [`Task::verdict_state`]. Only the daemon needs it,
    /// to plan a fix.
    #[serde(skip)]
    pub other_verdict: Option<TaskState>,
    /// Those of every run, in the order in which they ended.
    pub left_running: Vec<LeftRunning>,
    /// The branches that only moved forward to what the remote has, from the first run on. They are
    /// no signal.
    pub pulled: Vec<RefChange>,
    /// What Git does not ignore of it, which is left out of the commit.
    pub made_by_setup: Vec<MadeEntry>,
    /// What Nook has moved out of the worktree and then did not delete, because it could not tell
    /// whether somebody needs it. Nook never deletes it. Only the scheduler knows it.
    #[serde(default)]
    pub kept_output: Vec<PathBuf>,
    /// Those that exist in every run, in the order the steps ran.
    pub logs: Vec<StepLog>,
    /// When the last gate began, if it has not ended. Some file systems do not know it. `nook
    /// status --json` does not have it.
    #[serde(
        rename = "gate_runs_since_ms",
        default,
        with = "unix_millis::optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub gate_runs_since: Option<SystemTime>,
}

impl TaskDetails {
    /// The most important reason first.
    #[must_use]
    pub fn pull_request_problems(&self) -> Vec<Problem<'_>> {
        pull_request::problems(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    #[must_use]
    pub fn pull_request_readiness(&self) -> Readiness<'_> {
        pull_request::readiness(
            self.task.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
        .with(self.task.merge.merger.as_ref())
    }

    #[must_use]
    pub fn about_issue(&self) -> Option<String> {
        let is_open = !self.task.state.is_closed();
        is_open.then(|| self.issue_change.describe()).flatten()
    }

    #[must_use]
    pub fn about_other_commits(&self) -> Option<&'static str> {
        pull_request::about_other_commits(
            &self.pull_request_readiness(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }

    pub fn take_resume(&mut self, if_resumed: Result<IfResumed, String>) {
        match if_resumed {
            Ok(does) => self.if_resumed = Some(does),
            Err(why) => self.cannot_resume = Some(why),
        }
    }

    /// The last run, or an earlier one if a conversation or a fix since changed nothing.
    #[must_use]
    pub fn checked_run(&self) -> u32 {
        self.settled_in_run.unwrap_or(self.runs)
    }

    #[must_use]
    pub fn given_limit(&self, result: &CheckResult) -> Option<Duration> {
        let given = self.limits.iter().find(|limit| limit.name == result.name)?;
        (result.timeout == given.timeout).then_some(given.timeout)
    }

    /// The checks that the user can give more time, each with the limit that Nook suggests.
    #[must_use]
    pub fn did_not_finish(&self) -> Vec<GateLimit> {
        did_not_finish(&self.checks, self.checked_run())
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedAt {
    pub commit: String,
    pub contains: Vec<TaskId>,
    /// Why there, if it is a commit of the base branch. An older nook did not record it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<StartedBase>,
    /// The commit that `base` is about, if the task has taken in newer ones since. Then `commit` is
    /// the last of these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
}

impl StartedAt {
    /// Such as `1f3c5a7 with the changes of task 1, task 2`, or `None` if it started at the base
    /// branch without needing any.
    #[must_use]
    pub fn describe(&self) -> Option<String> {
        let tasks: Vec<_> = self
            .contains
            .iter()
            .map(|id| say!("task {id}", id))
            .collect();
        let commit = self.commit.get(..7).unwrap_or(&self.commit);
        (!tasks.is_empty()).then(|| {
            say!(
                "{commit} with the changes of {tasks}",
                commit,
                tasks = list(tasks)
            )
        })
    }

    /// What is special about the start, in a few words.
    #[must_use]
    pub fn told(&self) -> String {
        let base = || self.base.as_ref().map(StartedBase::to_string);
        { self.describe().or_else(base) }.unwrap_or_else(|| {
            let commit = self.commit.get(..7).unwrap_or(&self.commit);
            say!("{commit} without changes of other tasks", commit)
        })
    }

    /// All of it in sentences, with the whole commit, and with which `nook.toml` the last run had.
    #[must_use]
    pub fn explain(&self, settings: Option<&SettingsFrom>) -> String {
        let base = self.base.as_ref().map(|base| format!("{base}."));
        let start = self
            .describe()
            .or_else(|| base.is_none().then(|| self.told()));
        let start = start.map(|said| say!("Its branch started at {said}.", said));
        let settings = settings.map(|settings| format!("{settings}."));
        let commit = Some(self.commit.clone());
        let since = { self.first.as_ref() }.map(|_| {
            say!("It has taken in newer commits since then. Its changes are those after this one:")
                .to_owned()
        });
        let first = self.first.clone();
        let all = [base, first, start, settings, since, commit];
        let all = all.into_iter().flatten();
        all.collect::<Vec<_>>().join("\n\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentReport {
    pub run: u32,
    #[serde(default)]
    pub purpose: Purpose,
    pub agent: String,
    /// As it was called then. `None` for the one that every agent finds by itself, and until it
    /// starts.
    pub account: Option<AccountUsed>,
    /// Whether the agent has started, and is of a kind that can have several accounts. Without an
    /// `account`, it works with the one that it finds by itself.
    pub has_account: bool,
    /// Whether the agent was to go on in the conversation that it had.
    pub resumed: bool,
    /// `None` for an interactive or a resumed run without a prompt.
    pub prompt: Option<String>,
    pub agent_prompt: Option<String>,
    /// What Nook added because of its `kind`.
    pub added: AgentExtended,
    /// The prompt is then the one that the user confirmed.
    pub fix: Vec<Fault>,
    /// Read from the log once the agent has ended. `None` for a conversation, if it printed
    /// nothing, and if its log is gone.
    pub last_message: Option<LastMessage>,
    pub note: Option<AgentNote>,
    pub issue: Option<NoteIssue>,
    /// The ID of its last conversation, if Nook chose it or the agent told it.
    pub session: Option<String>,
    pub operations: Operations,
    /// What its agent used so far, with its subagents. `None` if it has not started.
    #[serde(default)]
    pub tokens: Option<Tokens>,
}

/// They are what the agent says, so nothing about the task is decided from them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operations {
    pub source: OperationsSource,
    /// It stays when the logs are deleted.
    pub refused: u32,
    /// At most [`LAST_REFUSED`], in order. They stay when the logs are deleted.
    pub last_refused: Vec<OperationRefused>,
    /// `None` for an agent whose kind tells Nook nothing and if the file is gone.
    pub log: Option<OperationsLog>,
}

impl Operations {
    pub fn add_refused(&mut self, refused: OperationRefused) {
        self.refused += 1;
        self.last_refused.push(refused);
        if self.last_refused.len() > LAST_REFUSED {
            self.last_refused.remove(0);
        }
    }
}

/// The limit keeps an agent that tries the same again and again from making the details long.
pub const LAST_REFUSED: usize = 20;

/// Whether Nook hears of the operations of an agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationsSource {
    #[default]
    NotStarted,
    NoKind,
    /// Agents of its kind have no hook that could tell.
    NoHook,
    /// The agent ended and had said nothing, so its hook did not run.
    Unheard,
    /// The agent asks Nook before each operation.
    Hook,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationsLog {
    pub total: usize,
    pub is_cut: bool,
    /// [`operation::log::read`](crate::operation::log::read) reads it.
    pub file: PathBuf,
}

impl AgentReport {
    /// As it was called when the agent started. `None` before that, and for an agent whose kind has
    /// no accounts.
    #[must_use]
    pub fn account_name(&self) -> Option<&str> {
        match &self.account {
            Some(account) => Some(account.name.as_str()),
            None => self.has_account.then_some(DEFAULT),
        }
    }

    #[must_use]
    pub fn new(run: u32, agent: String, prompt: Option<String>) -> Self {
        Self {
            run,
            purpose: Purpose::First,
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
            tokens: None,
        }
    }

    /// Whether its conversation is new, in one word. A new one costs other tokens than one that goes
    /// on, whatever the run was started for.
    #[must_use]
    pub fn conversation(&self) -> &'static str {
        if self.resumed {
            say!("resumed")
        } else {
            say!("new", as "a conversation of an agent")
        }
    }

    /// The same with the number of the run, for beside what it was started for. The number comes last,
    /// because a narrow line cuts off the end, and the order of the runs says it too.
    #[must_use]
    pub fn conversation_and_run(&self) -> String {
        let (conversation, run) = (self.conversation(), self.run);
        say!("{conversation}, run {run}", conversation, run)
    }

    /// Nook began a new conversation although it was to go on in the old one.
    pub fn begin_anew(&mut self) {
        self.resumed = false;
        if self.purpose == Purpose::Resume {
            self.purpose = Purpose::Retry;
        }
    }

    /// `None` for a fix, because Nook writes most of its prompt, and if the person wrote nothing.
    #[must_use]
    pub fn asked(&self) -> Option<&str> {
        self.prompt.as_deref().filter(|_| self.fix.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    /// The same as in its [`StepLog`]. A check that kept its result has the step of the run in
    /// which it ran.
    pub step: String,
    pub run: u32,
    /// `None` if the settings of the run have no such gate. Only the daemon knows it.
    #[serde(skip)]
    pub command: Option<String>,
    #[serde(flatten)]
    pub result: CheckResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnfinishedCheck {
    /// As in [`CheckReport`].
    pub step: String,
    pub run: u32,
    pub name: String,
    pub state: UnfinishedState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnfinishedState {
    Running,
    /// The run was cut short before the check ended.
    Stopped,
    /// It is the `waiting_check` of the task.
    Waiting,
    ToCome,
    /// An earlier check failed the task, or the run was cut short.
    DidNotRun,
}

/// Nook did not stop what still ran when the step had ended, and does not look again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftRunning {
    pub step: String,
    pub run: u32,
    pub name: String,
    /// Empty if Nook could not find out which ones.
    pub processes: Vec<LeftProcess>,
}

impl LeftRunning {
    /// Two setups of one run are one step, and so are two teardowns. A daemon that was killed while
    /// it started can have recorded the same processes as the next one.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepLog {
    /// Unique among the steps of the task: `setup`, `agent`, or `check-<number>`, and the same
    /// after `run-<run>/` in a later run. If a restarted daemon ran the checks of the run again,
    /// theirs is `pass-<pass>/check-<number>`.
    pub step: String,
    pub run: u32,
    /// The name of the check, `setup`, or `agent`. The same as `step` for a check whose log is
    /// there before its start was recorded.
    pub name: String,
    pub ended: bool,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
}

impl StepLog {
    #[must_use]
    pub fn is_gate(&self) -> bool {
        let step = self.step.rsplit('/').next();
        !matches!(step, Some("setup" | "agent" | "teardown"))
    }
}

#[cfg(test)]
mod tests;
