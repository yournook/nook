//! The events recorded for a task.
//!
//! An event is stored as its kind and its data as JSON. Both are part of the
//! database format: the kind names and field names below must never change,
//! and a new field must be optional so that older events still read.
//!
//! A new kind of event is a new variant of [`Event`], added together with a
//! migration in [`crate::store`] that raises the schema version, even if it
//! changes no table. An older nook then refuses the database as too new
//! instead of failing on an event it cannot read.
//!
//! Events are also part of the wire protocol, where a client that follows a
//! project receives them as they are recorded. A new kind of event therefore
//! also raises [`crate::protocol::PROTOCOL_VERSION`], so that a client that
//! does not know the kind never meets it.
//!
//! A new [`TaskState`] and a new [`SignalKind`] need both too, because an older
//! nook cannot read an event that names one.

use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{Agent, Gate, LoadedConfig, OnFail, Protect, RiskLevel, RiskRule, Worktree};
use crate::fix::Fault;
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::project::ProjectName;
use crate::pull_request::{PullRequestStatus, PullRequestUnreachable};
use crate::task::{TaskId, TaskState, TaskTitle};

/// Something that happened to a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum Event {
    /// The task was created. Always the first event of a task.
    #[serde(rename = "task_created")]
    TaskCreated(TaskCreated),
    /// The task moved to another state.
    #[serde(rename = "state_changed")]
    StateChanged(StateChanged),
    /// A check finished.
    #[serde(rename = "check_result")]
    CheckResult(CheckResult),
    /// The code state to verify was recorded.
    #[serde(rename = "commit_recorded")]
    CommitRecorded(CommitRecorded),
    /// The changes of the task against its base were recorded.
    #[serde(rename = "diff_summary_recorded")]
    DiffSummaryRecorded(DiffSummary),
    /// A process group was started for the task: its setup, agent, or check.
    #[serde(rename = "process_group_started")]
    ProcessGroupStarted(ProcessGroupStarted),
    /// Nook put files and links in the task's worktree. The last one counts.
    #[serde(rename = "worktree_prepared")]
    WorktreePrepared(WorktreePrepared),
    /// Refs other than the task branch, or shared Git settings, changed while the
    /// agent or the checks ran.
    #[serde(rename = "refs_changed")]
    RefsChanged(RefsChanged),
    /// The whole text for the agent was put together, right before its start.
    #[serde(rename = "agent_prompted")]
    AgentPrompted(AgentPrompted),
    /// The agent left a note for the user in its last message. Recorded once for a run,
    /// after the agent has ended.
    #[serde(rename = "note_left")]
    NoteLeft(AgentNote),
    /// The checks of a run are about to begin. Recorded once for a run, before the first
    /// of them starts or waits.
    #[serde(rename = "checks_planned")]
    ChecksPlanned(ChecksPlanned),
    /// A check is about to run.
    #[serde(rename = "check_started")]
    CheckStarted(CheckStarted),
    /// An exclusive check cannot start yet, because that of another task runs.
    /// Recorded again when the turn goes to a third task.
    #[serde(rename = "check_waiting")]
    CheckWaiting(CheckWaiting),
    /// No check failed the task, but something speaks against trusting the
    /// result.
    #[serde(rename = "signals_found")]
    SignalsFound(SignalsFound),
    /// The configuration of the task was fixed, right after the task left the
    /// queue.
    #[serde(rename = "config_recorded")]
    ConfigRecorded(ConfigRecorded),
    /// No check failed the task, and the risk of its changes was judged.
    #[serde(rename = "risk_judged")]
    RiskJudged(Risk),
    /// The branch and the worktree of the task were created. Recorded once, also
    /// for a task that runs several times.
    #[serde(rename = "worktree_created")]
    WorktreeCreated(WorktreeCreated),
    /// The commit of the task was pushed and is in an open pull request. Recorded
    /// after each push, once GitHub has told which pull request it is.
    #[serde(rename = "pull_request_recorded")]
    PullRequestRecorded(PullRequest),
    /// GitHub told something new about the pull request of the task.
    #[serde(rename = "pull_request_observed")]
    PullRequestObserved(Box<PullRequestStatus>),
    /// GitHub began not to answer about the pull request of the task.
    #[serde(rename = "pull_request_unreachable")]
    PullRequestUnreachable(PullRequestUnreachable),
    /// Nook could not push a Passed task on its own, or could not open its pull
    /// request. It leaves that to the user from then on.
    #[serde(rename = "push_failed")]
    PushFailed(PushFailed),
    /// The user opened an issue on GitHub from the note of a run, after they had seen
    /// it.
    #[serde(rename = "issue_opened")]
    IssueOpened(IssueOpened),
}

/// The data of [`Event::IssueOpened`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueOpened {
    /// The run whose note the issue is from.
    pub run: u32,
    /// The issue.
    #[serde(flatten)]
    pub issue: NoteIssue,
}

/// An issue that was opened from a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteIssue {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
}

/// The data of [`Event::TaskCreated`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCreated {
    /// The branch the task works on.
    pub branch: String,
    /// The worktree directory of the task. Must be valid UTF-8.
    pub worktree: PathBuf,
    /// The state the task starts in.
    pub state: TaskState,
    /// Why the task starts in that state.
    pub reason: String,
    /// What the user wrote. `None` in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The name of the agent. `None` in events older than this
    /// field, whose tasks run with the default agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the user expects the task to change. Empty if the user gave
    /// no scope, and in events older than this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// Whether the user talks to the agent on a terminal. Only then can a task
    /// that is newer than `prompt` have none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interactive: bool,
    /// The issue that the user started the task from, as they read it. `None` if there
    /// was none, and in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title that the user gave the task. `None` if they gave none, and in events
    /// older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
}

/// The data of [`Event::StateChanged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChanged {
    /// The state the task was in.
    pub from: TaskState,
    /// The state the task is now in.
    pub to: TaskState,
    /// Why the state changed.
    pub reason: String,
    /// The decision of a person that caused the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    /// What the agent runs with again, if the change starts or queues a retry, or
    /// starts a conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// Whether the user interrupted the task with this change. `false` in events older
    /// than this field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// The state from which the task once came to `to`, if this change brings it back
    /// there after a conversation in which nothing happened. The reason and the decision
    /// are then those of that time. `None` in events older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_from: Option<TaskState>,
    /// The new limits of the gates that did not finish, if the person let them go on
    /// with more time in a recheck. The other gates keep their results then. Each
    /// limit applies to the later runs of the task too. Empty in events older than
    /// this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_time: Vec<GateLimit>,
}

/// What a person asked for when they retried a task or started a conversation about
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    /// What the person wrote for the retry, without what they asked for before, which the
    /// agent gets too. If they wrote nothing, what they wrote for the task. For a
    /// conversation, what the last run was asked to do. `None` if that is nothing, as an
    /// interactive task can be started without a prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The name of the agent of this run.
    pub agent: String,
    /// Whether the user talks to the agent in this run. `None` in events older than
    /// this field, whose run is like the one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<bool>,
    /// What the agent is to fix, if the person let it fix something. The prompt is then
    /// the one that they confirmed, most of which Nook wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fix: Vec<Fault>,
}

impl StateChanged {
    /// Whether this change starts a new run of the task: a task that had ended
    /// is active again, or is queued to be.
    #[must_use]
    pub fn starts_run(&self) -> bool {
        self.from.is_finished() && !self.to.is_finished()
    }

    /// Whether the user caused this change, so that it is no news to them: they decided,
    /// they interrupted the task, or they ended a conversation that changed nothing,
    /// after which the task is where it was. `talked` is whether the run was a
    /// conversation. A fix that changed nothing goes back the same way, and is news.
    #[must_use]
    pub fn is_by_user(&self, talked: bool) -> bool {
        let goes_back = talked && (self.from, self.to) == (TaskState::Running, TaskState::Passed);
        self.decision.is_some() || self.interrupted || self.back_from.is_some() || goes_back
    }

    /// The state that tells how the task came to `to`: the one before this change, or
    /// the one of the time that this change brings back.
    #[must_use]
    pub fn previous_state(&self) -> TaskState {
        self.back_from.unwrap_or(self.from)
    }

    /// Whether the user started a conversation about the task with this change. Every
    /// other run starts in another state than Running.
    #[must_use]
    pub fn starts_conversation(&self) -> bool {
        self.starts_run() && self.to == TaskState::Running
    }

    /// Whether the user talks to the agent from this change on, if it says so.
    pub(crate) fn interactive(&self) -> Option<bool> {
        self.retry.as_ref().and_then(|retry| retry.interactive)
    }
}

/// The run that the last of `events` belongs to, counted from 1. A run starts
/// with the task and with every change that makes a finished task active or queued
/// again: a recheck, a retry, or a conversation, also one in which nothing happened. It is
/// how many runs the task has had, as the board and `nook status` show it. Only the
/// changes of the state count, so the other events may be left out.
#[must_use]
pub fn current_run(events: &[RecordedEvent]) -> u32 {
    let starts = events.iter().filter(
        |recorded| matches!(&recorded.event, Event::StateChanged(change) if change.starts_run()),
    );
    1 + u32::try_from(starts.count()).unwrap_or(u32::MAX - 1)
}

/// A decision of a person about a task that needs review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// Who decided.
    pub by: Decider,
    /// The commit of the task that was decided about: the last one recorded,
    /// which the checks ran against.
    pub commit: String,
    /// What was decided, and why.
    #[serde(flatten)]
    pub verdict: Verdict,
}

/// Who made a [`Decision`], as opposed to a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    /// The person who runs nook.
    User,
}

/// What a person decided.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The task passes, with a reason if the person gave one.
    Approved { reason: Option<String> },
    /// The task fails, for a reason that was required.
    Rejected { reason: String },
}

/// The data of [`Event::CheckResult`].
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

/// The data of [`Event::ChecksPlanned`].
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

/// The data of [`Event::CheckStarted`].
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

/// The data of [`Event::CommitRecorded`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecorded {
    /// The commit that holds the task's changes.
    pub commit: String,
    /// Whether nook made the commit. `false` means there were no changes left
    /// to commit and `commit` is the head of the task branch as it was.
    pub created: bool,
}

/// A pull request on GitHub that has the changes of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
    /// Its title when it was recorded.
    pub title: String,
    /// The last commit of the task that Nook pushed to it.
    pub commit: String,
}

/// The data of [`Event::PushFailed`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushFailed {
    /// The commit of the task that its pull request lacks.
    pub commit: String,
    /// Why, and whether only the pull request is missing.
    pub detail: String,
}

/// The data of [`Event::DiffSummaryRecorded`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    /// The commit the changes are counted against.
    pub base_commit: String,
    /// Every changed file.
    pub files: Vec<FileChange>,
}

/// One changed file in a [`DiffSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    /// The path of the file, relative to the repository root.
    pub path: String,
    /// Lines added, or `None` for a binary file.
    pub added: Option<u64>,
    /// Lines deleted, or `None` for a binary file.
    pub deleted: Option<u64>,
}

/// The data of [`Event::ProcessGroupStarted`].
///
/// After a crash, the daemon that starts next stops the group, so that no
/// process of a task that is already Error keeps running. The boot ID tells
/// whether the group ID still names that group: after a reboot it may name
/// an unrelated one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessGroupStarted {
    /// The ID of the process group.
    pub pgid: u32,
    /// The ID of the boot the group was started in, from
    /// [`crate::recovery::boot_id`].
    pub boot_id: String,
}

/// The data of [`Event::WorktreeCreated`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeCreated {
    /// The commit that the task branch started at, which the changes of every run
    /// are counted against.
    pub base_commit: String,
}

/// The data of [`Event::WorktreePrepared`]: what nook put in the worktree, so
/// that cleaning the task can tell it from the work of the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreePrepared {
    /// The files copied for `worktree.copy`.
    pub copied: Vec<CopiedFile>,
    /// The symlinks made for `worktree.shared`.
    pub shared: Vec<SharedLink>,
}

/// One copied file in [`WorktreePrepared`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedFile {
    /// The path of the file, relative to the worktree.
    pub path: PathBuf,
    /// The SHA-256 of its content when the preparation ended, in hexadecimal.
    pub sha256: String,
}

/// One symlink in [`WorktreePrepared`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedLink {
    /// The path of the link, relative to the worktree.
    pub path: PathBuf,
    /// The directory it points to.
    pub target: PathBuf,
}

/// The data of [`Event::RefsChanged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefsChanged {
    /// Every changed ref, ordered by name. Never empty.
    pub changes: Vec<RefChange>,
}

/// One branch or tag in [`RefsChanged`], or one Git setting that every task of
/// the repository shares.
///
/// A ref holds the hash of a commit, or of the tag object for an annotated tag.
/// A symbolic ref holds `ref: ` and the name of the ref it points to. A setting
/// holds a hash of its value, because the value can be a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefChange {
    /// The full name, such as `refs/heads/main`. The name of a setting does not
    /// start with `refs/`.
    pub name: String,
    /// What the ref held before the agent started, or `None` if it did not
    /// exist.
    pub old: Option<String>,
    /// What the ref held after the agent ended, or `None` if it was deleted.
    pub new: Option<String>,
}

impl fmt::Display for RefChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = &self.name;
        match (&self.old, &self.new) {
            _ if !name.starts_with("refs/") => write!(f, "{name} changed"),
            (Some(old), Some(new)) => write!(f, "{name} moved from {old} to {new}"),
            (None, Some(new)) => write!(f, "{name} was created at {new}"),
            (Some(old), None) => write!(f, "{name} was deleted at {old}"),
            (None, None) => write!(f, "{name} did not change"),
        }
    }
}

/// The data of [`Event::AgentPrompted`]. There is no such event for an
/// interactive agent that was started without a prompt.
///
/// The settings can change while a task is queued, so the text is known only
/// once the task has left the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPrompted {
    /// The name of the agent.
    pub agent: String,
    /// The whole text: the `prompt` of the agent with what the user wrote in
    /// place of `{task}`, and after it [`FORM`](crate::note::FORM) if nobody talks to the
    /// agent.
    pub prompt: String,
}

/// The data of [`Event::NoteLeft`]: what the agent wants somebody to know. The agent
/// wrote it, so it can be wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNote {
    /// The text, which is never blank and has no control characters other than line
    /// breaks.
    pub text: String,
    /// Whether the note was too long and only its beginning is here.
    pub is_cut: bool,
    /// Whether the note had its beginning and its end. Without one of them, `text` can
    /// have more of the last message than what was meant as the note.
    pub is_complete: bool,
}

/// The data of [`Event::ConfigRecorded`]: the settings of both files, merged, as
/// the task runs with them. A later change of either file does not reach it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigRecorded {
    /// The commit that the `nook.toml` of the repository was read from, or that
    /// has none.
    pub config_commit: String,
    /// How many tasks of the project may run at once.
    pub max_parallel: NonZeroUsize,
    /// The agents, each with the file it is from. The first is the default.
    pub agents: Vec<Agent>,
    /// The gates, each with the file it is from.
    pub gates: Vec<Gate>,
    /// The rules for protected files, each with the file it is from. Events older
    /// than this field have none.
    #[serde(default)]
    pub protect: Vec<Protect>,
    /// The rules for the risk, each with the file it is from. Events older than
    /// this field have none.
    #[serde(default)]
    pub risk: Vec<RiskRule>,
    /// Whether Nook pushes the task on its own when it has passed. Events older than
    /// this field say no, so that an update pushes no task from before it.
    #[serde(default)]
    pub auto_pull_request: bool,
    /// How the worktree was prepared. After a retry that prepared it again, `copy`
    /// and `shared` also name what an earlier run had put there.
    pub worktree: Worktree,
    /// The names of the variables in `[env]`, in order. Their values are left
    /// out, because they can be secrets.
    pub env: Vec<String>,
}

impl From<&LoadedConfig> for ConfigRecorded {
    fn from(loaded: &LoadedConfig) -> Self {
        let config = &loaded.config;
        Self {
            config_commit: loaded.config_commit.clone(),
            max_parallel: config.max_parallel,
            agents: config.agents.clone(),
            gates: config.gates.clone(),
            protect: config.protect.clone(),
            risk: config.risk.clone(),
            auto_pull_request: config.auto_pull_request,
            worktree: config.worktree.clone(),
            env: config.env.keys().cloned().collect(),
        }
    }
}

/// The data of [`Event::RiskJudged`]: how much harm the task does if it is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Risk {
    /// The highest level of the `rules`, or low without one.
    pub level: RiskLevel,
    /// Every rule that matches a changed file, the highest level first and
    /// otherwise in the order of the settings. Files outside the scope of the
    /// task are in a high rule of their own, after those of the settings.
    pub rules: Vec<MatchedRiskRule>,
}

/// A [`RiskRule`], or the scope of the task, in [`Risk`] with the changed files
/// that it makes risky.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchedRiskRule {
    /// The level of the rule.
    pub level: RiskLevel,
    /// The reason of the rule.
    pub reason: String,
    /// The paths of the files, relative to the repository root. Never empty.
    pub files: Vec<String>,
}

/// The data of [`Event::SignalsFound`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalsFound {
    /// Every signal of the task, in order. Never empty.
    pub signals: Vec<Signal>,
}

/// A fact that keeps a task that no check failed from being Passed until a person
/// has looked at it.
///
/// Signals are ordered by their kind, in the order of [`SignalKind`], then by
/// their subject, and then by their detail.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Signal {
    /// What was found.
    pub kind: SignalKind,
    /// What it is about, or `None` if that is the whole task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<Subject>,
    /// What a person has to know, in words that do not need the subject.
    pub detail: String,
}

/// What a [`Signal`] is about, so that a client can lead there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Subject {
    /// A file that the task changed.
    File {
        /// The path of the file, relative to the repository root.
        path: String,
        /// The line, from 1, if the signal is about one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    /// A check that ran.
    Check {
        /// The name of the gate.
        name: String,
    },
    /// A ref or a shared Git setting that changed, as in [`RefChange`].
    Ref {
        /// The full name.
        name: String,
        /// What it held before, or `None` if it did not exist.
        old: Option<String>,
        /// What it held after, or `None` if it was deleted.
        new: Option<String>,
    },
    /// The note that an agent left.
    Note {
        /// The run of the agent, counted from 1.
        run: u32,
    },
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { path, line: None } => f.write_str(path),
            Self::File {
                path,
                line: Some(line),
            } => write!(f, "{path}:{line}"),
            Self::Check { name } => write!(f, "check {name:?}"),
            Self::Ref { name, .. } => f.write_str(name),
            Self::Note { run } => write!(f, "note of run {run}"),
        }
    }
}

/// What a [`Signal`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    /// The task has the same files as its base commit.
    NothingChanged,
    /// The task has no gate.
    NoGate,
    /// A gate with [`OnFail::Review`] did not pass.
    GateNotPassed,
    /// The task added, changed, or deleted a file that a
    /// [`Protect`] rule matches, or the `nook.toml`.
    ProtectedFileChanged,
    /// The task added, changed, or deleted a file that a [`RiskRule`] with
    /// [`RiskLevel::High`] matches, or that is outside the scope of the task.
    HighRisk,
    /// A check had another outcome in an earlier run of the task, on the same
    /// commit, with the same command and the same environment.
    ResultChanged,
    /// A Rust test was removed, runs less often, or asserts less.
    TestWeakened,
    /// The tests of a changed Rust file could not be read, so a weakened one may
    /// have been missed.
    TestsNotCompared,
    /// A branch or tag other than the task branch, or a shared Git setting,
    /// changed while the task ran.
    RefChanged,
    /// The agent left a note for the user, and nobody has decided about the task since.
    NoteLeft,
}

impl SignalKind {
    /// The stored name of the kind, which is also its serde name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NothingChanged => "nothing_changed",
            Self::NoGate => "no_gate",
            Self::GateNotPassed => "gate_not_passed",
            Self::ProtectedFileChanged => "protected_file_changed",
            Self::HighRisk => "high_risk",
            Self::ResultChanged => "result_changed",
            Self::TestWeakened => "test_weakened",
            Self::TestsNotCompared => "tests_not_compared",
            Self::RefChanged => "ref_changed",
            Self::NoteLeft => "note_left",
        }
    }
}

/// An event as stored.
///
/// On the wire it reads
/// `{"seq":5,"task":1,"recorded_at_ms":1700000000000,"kind":"state_changed","data":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedEvent {
    /// The position of the event among all events of the project, from 1.
    pub seq: u64,
    /// The task the event belongs to.
    pub task: TaskId,
    /// When the event was recorded, to the millisecond.
    #[serde(rename = "recorded_at_ms", with = "unix_millis")]
    pub recorded_at: SystemTime,
    /// The event.
    #[serde(flatten)]
    pub event: Event,
}

/// The milliseconds since the epoch that stand for `time`, or 0 for a time
/// before the epoch.
pub(crate) fn to_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

/// The time that `millis` milliseconds since the epoch stand for.
pub(crate) fn from_millis(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Stores a [`SystemTime`] as a whole number of milliseconds since the epoch.
pub(crate) mod unix_millis {
    use std::time::SystemTime;

    use serde::{Deserialize, Deserializer, Serializer};

    use super::{from_millis, to_millis};

    pub(crate) fn serialize<S: Serializer>(
        time: &SystemTime,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(to_millis(*time))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SystemTime, D::Error> {
        i64::deserialize(deserializer).map(from_millis)
    }
}

/// Stores a [`Duration`] as a whole number of milliseconds.
pub(crate) mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(
        duration: &Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }

    /// The same for a duration that may be missing.
    pub(crate) mod optional {
        use std::time::Duration;

        use serde::{Deserialize, Deserializer, Serializer};

        #[expect(clippy::ref_option, reason = "serde passes a reference to the field")]
        pub(crate) fn serialize<S: Serializer>(
            duration: &Option<Duration>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match duration {
                Some(duration) => super::serialize(duration, serializer),
                None => serializer.serialize_none(),
            }
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Duration>, D::Error> {
            Option::<u64>::deserialize(deserializer).map(|millis| millis.map(Duration::from_millis))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::{Event, RecordedEvent, StateChanged, current_run};
    use crate::task::TaskId;
    use crate::task::TaskState::{
        self, Error, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
    };

    fn change(from: TaskState, to: TaskState) -> StateChanged {
        StateChanged {
            from,
            to,
            reason: "test".to_owned(),
            decision: None,
            retry: None,
            interrupted: false,
            back_from: None,
            more_time: Vec::new(),
        }
    }

    #[test]
    fn a_change_that_brings_a_task_back_is_by_the_user_and_has_the_state_from_before() {
        let failed = change(Verifying, Failed);
        assert!(!failed.is_by_user(true));
        assert_eq!(failed.previous_state(), Verifying);

        let back = StateChanged {
            back_from: Some(NeedsReview),
            ..change(Running, Failed)
        };
        assert!(back.is_by_user(true));
        assert_eq!(back.previous_state(), NeedsReview);
    }

    fn recorded(seq: u64, event: Event) -> RecordedEvent {
        RecordedEvent {
            seq,
            task: TaskId::new(1).unwrap(),
            recorded_at: UNIX_EPOCH,
            event,
        }
    }

    #[test]
    fn a_run_starts_when_a_task_that_has_ended_is_active_again() {
        for (from, to, starts) in [
            (Running, Verifying, false),
            (Verifying, Failed, false),
            (Failed, Verifying, true),
            (NeedsReview, Verifying, true),
            (Error, Verifying, true),
            (NeedsReview, Passed, false),
            (Failed, Preparing, true),
            (Error, Queued, true),
            (Queued, Preparing, false),
        ] {
            assert_eq!(change(from, to).starts_run(), starts, "{from} to {to}");
        }
    }

    #[test]
    fn the_run_is_counted_from_the_events_alone() {
        let changes = [
            (Running, Verifying),
            (Verifying, Failed),
            (Failed, Verifying),
            (Verifying, NeedsReview),
            (NeedsReview, Verifying),
            (Verifying, Error),
        ];
        let events: Vec<RecordedEvent> = changes
            .into_iter()
            .zip(1..)
            .map(|((from, to), seq)| recorded(seq, Event::StateChanged(change(from, to))))
            .collect();

        let runs: Vec<u32> = (0..=events.len())
            .map(|end| current_run(&events[..end]))
            .collect();

        assert_eq!(runs, [1, 1, 1, 2, 2, 3, 3]);
    }
}
