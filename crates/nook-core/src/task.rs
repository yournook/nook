//! Tasks: one run of a coding agent on its own branch and worktree.

pub(crate) mod event;
pub(crate) mod fold;
pub(crate) mod history;
mod lost_conversation;
mod needs;
mod stopped_by;
mod worktrees;

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::SystemTime;

use nook_agent::ReachedLimit;
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::account::AccountId;
use crate::activity::Activity;
use crate::by_hand::ByHand;
use crate::conflicts::TaskConflicts;
use crate::dependency::{Blocker, Holder};
use crate::earlier::Earlier;
use crate::event::{
    CheckStarted, CheckWaiting, IssueChange, PullRequest, PushFailed, StartConflict, StartFailed,
    UpdateConflict, unix_millis,
};
use crate::file_plan::FromFile;
use crate::hold::Hold;
use crate::issue::Issue;
use crate::lead::event::ByLead;
use crate::limit_wait::LimitWait;
use crate::pattern::PathPattern;
use crate::protocol::NoRoom;
use crate::pull_request::{
    self, AppliedRule, Closing, Problem, PullRequestStatus, PullRequestUnreachable, Readiness,
    RuleRetries,
};
use crate::queue::{Priority, PrioritySource, Turn};
use crate::reach::Reach;
use crate::retry::auto::AutoRetries;
use crate::taken_in::TakenTask;

pub use lost_conversation::BeforeResume;
pub use needs::{Need, NotClosed};
pub use stopped_by::StoppedBy;
pub use worktrees::Worktrees;

/// The ID of a task, a sequential number per project starting at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct TaskId(u64);

impl TaskId {
    /// The task ID `id`, or `None` for 0, which is never a task ID.
    #[must_use]
    pub fn new(id: u64) -> Option<Self> {
        (id != 0).then_some(Self(id))
    }

    /// The ID as a number.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for TaskId {
    type Error = &'static str;

    fn try_from(id: u64) -> Result<Self, Self::Error> {
        Self::new(id).ok_or("0 is not a task ID")
    }
}

/// Reads a task ID as the command line gives it.
impl FromStr for TaskId {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let id = text.parse::<u64>().map_err(|error| error.to_string())?;
        Self::try_from(id).map_err(str::to_owned)
    }
}

impl From<TaskId> for u64 {
    fn from(id: TaskId) -> Self {
        id.get()
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl ToSql for TaskId {
    fn to_sql(&self, assign: Assign) -> rusqlite::Result<()> {
        self.0.to_sql(assign)
    }
}

impl FromSql for TaskId {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match u64::column_result(value)? {
            0 => Err(FromSqlError::OutOfRange(0)),
            id => Ok(Self(id)),
        }
    }
}

/// The state of a task.
///
/// The names returned by [`TaskState::as_str`], which are also its serde names,
/// are stored in the database, so they must never change.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    strum::Display,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum TaskState {
    /// Waiting because a task that it needs is not done.
    Waiting,
    /// Waiting because the concurrency limit is reached.
    Queued,
    /// Creating the worktree and running setup.
    Preparing,
    /// The agent process is running.
    Running,
    /// The agent has exited; committing changes and running checks.
    Verifying,
    /// No check failed, but a signal was found, so a person has to decide.
    NeedsReview,
    /// All checks passed and no signal was found, or the user approved the task.
    Passed,
    /// A check failed or timed out, or the user rejected the task.
    Failed,
    /// Something other than a check went wrong.
    Error,
    /// The worktree was removed by the user.
    Cleaned,
    /// The user gave the task up, or Nook did before it started, because its issue was
    /// closed or lost the label. Its worktree is removed and its branch kept, so
    /// that it can run again.
    Dropped,
    /// Its pull request was merged on GitHub. Its worktree is removed, and so is its local
    /// branch if the pull request had all of it.
    Merged,
}

impl TaskState {
    /// Whether the task has ended, so that nothing more happens to it unless
    /// the user decides about it, runs it or its checks again, or closes it.
    #[must_use]
    pub fn is_finished(self) -> bool {
        match self {
            Self::Waiting | Self::Queued | Self::Preparing | Self::Running | Self::Verifying => {
                false
            }
            Self::NeedsReview
            | Self::Passed
            | Self::Failed
            | Self::Error
            | Self::Cleaned
            | Self::Dropped
            | Self::Merged => true,
        }
    }

    /// Whether the task is to run and has not started: it waits for other tasks or for a
    /// slot.
    #[must_use]
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Waiting | Self::Queued)
    }

    /// Whether the work of the task is done, so that a task that needs it can start.
    #[must_use]
    pub fn is_done(self) -> bool {
        matches!(self, Self::Passed | Self::Merged)
    }

    /// Whether something runs in the task. [`Task::takes_slot`] says whether it then takes
    /// one of the slots.
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running | Self::Verifying)
    }

    /// Whether the user is done with the task, so that it no longer holds its
    /// branch and its worktree.
    #[must_use]
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Cleaned | Self::Dropped | Self::Merged)
    }

    /// The stored name of the state.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// The longest title that GitHub takes, in characters.
const LONGEST_TITLE: usize = 256;

/// The title that the user gave a task, for people who read its pull request and its
/// commits. It is one line that is not blank, without control characters, and short
/// enough for GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TaskTitle(String);

impl TaskTitle {
    /// The title as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for TaskTitle {
    type Err = Error;

    fn from_str(title: &str) -> Result<Self, Error> {
        let title = title.trim();
        let invalid =
            |reason: &'static str| Error::other(format!("invalid task title {title:?}: {reason}"));
        if title.is_empty() {
            return Err(invalid("it is blank"));
        }
        if title.chars().any(char::is_control) {
            return Err(invalid("it contains a control character"));
        }
        if title.chars().count() > LONGEST_TITLE {
            return Err(invalid("it is longer than 256 characters"));
        }
        Ok(Self(title.to_owned()))
    }
}

impl TryFrom<String> for TaskTitle {
    type Error = Error;

    fn try_from(title: String) -> Result<Self, Error> {
        title.parse()
    }
}

impl From<TaskTitle> for String {
    fn from(title: TaskTitle) -> Self {
        title.0
    }
}

/// An agent that stopped at a limit of its plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitStop {
    /// The limit.
    #[serde(flatten)]
    pub limit: ReachedLimit,
    /// The account whose limit it is, or `None` for the one that every agent finds by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// When the agent stopped. What it told about its usage before that is old.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// Whether this is how the task ended last, so that a task in Error is there because of the
    /// limit. A later run can end for another reason before its agent starts. A conversation in
    /// which nothing happened does not count as an end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_last_end: bool,
}

/// A task as it is now, which [`fold`] derives from its events.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the task"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// The ID of the task.
    pub id: TaskId,
    /// The branch the task works on.
    pub branch: String,
    /// The worktree directory of the task.
    pub worktree: PathBuf,
    /// The current state.
    pub state: TaskState,
    /// Why the task entered its current state.
    pub reason: String,
    /// What stopped it, if it is in Error and that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
    /// What the agent is asked to do. `None` if the user started a conversation
    /// without a prompt.
    pub prompt: Option<String>,
    /// Whether a person changed the prompt before the task started. A later change of its issue
    /// then leaves it alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_own_prompt: bool,
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// Whether the last run is a conversation, also while its gates run. It takes no slot
    /// then.
    pub talks: bool,
    /// The files that the user expects the task to change. Empty if they named none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// The projects that its agents can read, if it is not only its own. It never changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
    /// The tasks that the user wants done before this one starts. It also needs those of
    /// `blocked_by`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// The issues that block that of the task on GitHub, or that did when it started. Only a
    /// task that a label made has some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Blocker>,
    /// The tasks that it needs and that are not done, with their states as they are now, if the task is
    /// Waiting. No event says it: it comes from the other tasks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_back_by: Vec<Holder>,
    /// The earlier tasks whose changes its branch has, with what became of them since. Empty
    /// as long as it has no branch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Earlier>,
    /// The conflict that keeps newer changes of those tasks out of the branch, if an update
    /// found one and it is not solved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_conflict: Option<Box<UpdateConflict>>,
    /// The other tasks whose pull requests Nook had it take in before its gates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken_in: Vec<TakenTask>,
    /// The priority that the user or the labels of its issue gave it.
    /// [`Task::effective_priority`] is the one that counts.
    pub priority: Priority,
    /// Who decides that priority.
    pub priority_from: PrioritySource,
    /// Where it is among the tasks that wait to start, if it is one of them.
    pub turn: Option<Box<Turn>>,
    /// When the task entered its current state, in milliseconds since the epoch.
    #[serde(rename = "state_since_ms", with = "unix_millis")]
    pub state_since: SystemTime,
    /// The sequence number of the event with which it did.
    pub state_event: u64,
    /// The sequence number of the event that asked for its last run: its creation, or the
    /// change of its state with which the run began or began to wait.
    pub run_event: u64,
    /// How many runs the task has had, counting the one that runs or is to run: 1, and one
    /// more for each recheck, each retry, and each conversation, also if nothing happened
    /// in it.
    pub runs: u32,
    /// The state before the current one, or `None` for a task that has only
    /// been created. It tells where a task that ended in an error stopped.
    pub previous_state: Option<TaskState>,
    /// What it was when the user resumed it, as long as that run goes on, and after it if the
    /// conversation could not go on. [`Task::verdict_state`] and [`Task::rejection`] say
    /// what that means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_resume: Option<Box<BeforeResume>>,
    /// The check that runs now, if one does. Only a Verifying task has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_check: Option<CheckStarted>,
    /// The check that waits for that of another task, if one does. A task has never
    /// both this and a `running_check`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_check: Option<Box<CheckWaiting>>,
    /// Whether every check that ended since the checks began last has passed, or `None` if
    /// none has ended.
    pub checks_passed: Option<bool>,
    /// The commit with the changes of the task, or `None` as long as there is none
    /// and if nothing changed.
    pub commit: Option<String>,
    /// Whether an agent has worked since, so that what the task has now is in the files of its
    /// worktree. Also after a stop or a failure, when Nook commits nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_uncommitted: bool,
    /// The same before its agent began to work last, for when nothing happens then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_uncommitted: bool,
    /// What its branch has besides what Nook recorded, if the task has ended and Nook found
    /// something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_hand: Option<Box<ByHand>>,
    /// The pull request that Nook opened for the task, if it did.
    pub pull_request: Option<PullRequest>,
    /// What GitHub said about that pull request last, if it was asked already.
    pub pull_request_status: Option<PullRequestStatus>,
    /// Why that is old, if GitHub does not answer anymore.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// Why Nook did not push the commit on its own, if it tried and failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push_failed: Option<PushFailed>,
    /// That its pull request was closed without a merge, until somebody decides what becomes of
    /// the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closing: Option<Box<Closing>>,
    /// The rule about its closed pull request that dropped the task, while it is dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_by: Option<Box<AppliedRule>>,
    /// Which comments on a closed pull request had the task done again.
    #[serde(default, skip_serializing_if = "RuleRetries::is_empty")]
    pub rule_retries: Box<RuleRetries>,
    /// The issue that the task was made from, as the agent gets it.
    pub issue: Option<Issue>,
    /// Whether the label of the issue made the task.
    pub by_label: bool,
    /// The lead that made the task, if no person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_lead: Option<Box<ByLead>>,
    /// What became of the issue on GitHub since, if Nook follows it.
    pub issue_change: IssueChange,
    /// The title that the user gave the task, if they did. [`Task::title`] is never
    /// missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub given_title: Option<TaskTitle>,
    /// The file that describes it, if that is known. Only the daemon compares it with a new one,
    /// so a [`Snapshot`](crate::protocol::Snapshot) does not have it.
    #[serde(skip)]
    pub from_file: Option<Box<FromFile>>,
    /// The agent of its last run that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The first line of the last note that an agent left, until a person decides about
    /// the task.
    pub note: Option<String>,
    /// The account that its last agent used, or `None` for the one that every agent finds by
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// The limit of the plan at which its agent stopped, until an agent of the task ends in
    /// another way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at_limit: Option<LimitStop>,
    /// What decides whether Nook retries it by itself. [`Task::next_start`] says when.
    #[serde(default, skip_serializing_if = "AutoRetries::is_empty")]
    pub retries: AutoRetries,
    /// What decides whether Nook resumes it by itself after a limit of the plan.
    /// [`Task::next_start`] says when.
    #[serde(default, skip_serializing_if = "LimitWait::is_empty")]
    pub limit_wait: LimitWait,
    /// Why Nook did not start it by itself when that was due, if it tried and failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_failed: Option<StartFailed>,
    /// What the agent or the check that runs is doing, or `None` if none runs. No event says
    /// it: only the daemon that runs it knows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
    /// What the machine lacks, if the task is queued and waits for that. Only a client that
    /// follows the project knows it, see [`LiveTasks`](crate::subscription::LiveTasks).
    #[serde(skip)]
    pub no_room: Option<Box<NoRoom>>,
    /// What holds back every queued task now, if this is one: that the project is stopped, or that
    /// each slot is in use. If its next start is an automatic retry, also if it is not queued yet,
    /// it is that those of the project are stopped. Only such a client knows it too.
    #[serde(skip)]
    pub queue_hold: Option<Box<Hold>>,
    /// What keeps the rules about its closed pull request from deciding now, if something does.
    /// Nook tries again. Only such a client knows it too.
    #[serde(skip)]
    pub rule_put_off: Option<String>,
    /// That its pull request was merged and Nook could not close it, but tries again. Only such a
    /// client knows it too.
    #[serde(skip)]
    pub not_closed: Option<NotClosed>,
    /// What is known about its conflicts with other tasks and with the base branch. `None` if it has
    /// nothing that is not merged. Only such a client knows it too.
    #[serde(skip)]
    pub conflicts: Option<Box<TaskConflicts>>,
    /// The worktrees that it has had. Only the daemon looks for them on the disk, so a
    /// [`Snapshot`](crate::protocol::Snapshot) does not have them.
    #[serde(skip)]
    pub worktrees: Worktrees,
}

impl Task {
    /// What the task is about, in one line for people: the title that the user gave it, or
    /// else the first line of the prompt that is not blank, or else the branch.
    #[must_use]
    pub fn title(&self) -> String {
        if let Some(given) = &self.given_title {
            return given.as_str().to_owned();
        }
        let mut lines = self.prompt.iter().flat_map(|prompt| prompt.lines());
        let first = lines.find(|line| !line.trim().is_empty());
        let title = first.unwrap_or(&self.branch).trim();
        title.chars().take(LONGEST_TITLE).collect()
    }

    /// Whether the task waits for its first run, so that it has nothing in git and nobody
    /// has seen its prompt. One that waits to run again has a worktree.
    #[must_use]
    pub fn never_ran(&self) -> bool {
        self.state.is_pending() && self.runs == 1
    }

    /// The number of the issue that it is from.
    pub(crate) fn issue_number(&self) -> Option<u64> {
        self.issue.as_ref().map(|issue| issue.number)
    }

    /// Whether the labels of its issue on GitHub still change its priority. That is so until
    /// its first run, unless a person sets the priority before.
    pub(crate) fn follows_priority(&self) -> bool {
        self.priority_from == PrioritySource::Labels && self.never_ran()
    }

    /// The priority that decides when the task starts: its own, or the one that it
    /// [took over](crate::queue::TakenOver).
    #[must_use]
    pub fn effective_priority(&self) -> Priority {
        let taken_over = self.turn.as_ref().and_then(|turn| turn.taken_over);
        taken_over.map_or(self.priority, |taken_over| taken_over.priority)
    }

    /// The Dropped and Cleaned tasks that it waits for, directly or through others. As long
    /// as there is one, the task needs a person.
    #[must_use]
    pub fn stuck_behind(&self) -> &[Holder] {
        self.turn.as_ref().map_or(&[], |turn| &turn.stuck_behind)
    }

    /// The tasks that run and keep it in the queue, because they may change the same files.
    #[must_use]
    pub fn same_files(&self) -> &[TaskId] {
        self.turn.as_ref().map_or(&[], |turn| &turn.same_files)
    }

    /// The conflict between the changes that it needs, if one was found and is not solved.
    pub(crate) fn conflict(&self) -> Option<&StartConflict> {
        self.turn.as_ref()?.conflict.as_deref()
    }

    /// The conflict that a person has to solve now, see [`Turn::open_conflict`].
    #[must_use]
    pub fn open_conflict(&self) -> Option<&StartConflict> {
        self.turn.as_ref()?.open_conflict(&self.held_back_by)
    }

    /// Whether the task takes one of the slots of its project.
    #[must_use]
    pub fn takes_slot(&self) -> bool {
        self.state.is_active() && !self.talks
    }

    /// Takes in what the agent or the check that runs is doing. A task in which nothing runs
    /// has no activity, also if it ended after somebody looked.
    pub(crate) fn tell(&mut self, activity: Option<Activity>) {
        let runs = self.state == TaskState::Running || self.running_check.is_some();
        self.activity = activity.filter(|_| runs);
    }

    /// Whether the agent waits for the user, so that the task needs them although it
    /// has not ended.
    #[must_use]
    pub fn waits_for_user(&self) -> bool {
        self.activity
            .is_some_and(|activity| activity.waits_for_user)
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

    /// Whether something is wrong with the task that its agent can fix: a gate, unless a
    /// person rejected the task, its pull request, or a conflict with newer changes that it
    /// needs. [`crate::fix`] says what.
    #[must_use]
    pub fn can_be_fixed(&self) -> bool {
        match self.verdict_state() {
            TaskState::NeedsReview | TaskState::Passed if self.update_conflict.is_some() => true,
            TaskState::Failed => self.rejection().is_none(),
            TaskState::Passed => {
                let problems = self.pull_request_problems();
                { problems.iter() }.any(|problem| *problem != Problem::Merged)
            }
            _ => false,
        }
    }

    /// Why the pull request of the task needs the user, with the most important reason
    /// first. The verdict of the task is not one of them, and stays what it is. Neither is a merge
    /// as long as only the first try to close the task failed, see [`NotClosed::MayPass`].
    #[must_use]
    pub fn pull_request_problems(&self) -> Vec<Problem<'_>> {
        let mut problems = pull_request::problems(
            self.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        );
        if self.not_closed == Some(NotClosed::MayPass) {
            problems.retain(|problem| *problem != Problem::Merged);
        }
        problems
    }

    /// Whether the pull request of the task can be merged now, and if not, why.
    #[must_use]
    pub fn pull_request_readiness(&self) -> Readiness<'_> {
        pull_request::readiness(
            self.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::path::PathBuf;
    use std::time::UNIX_EPOCH;

    use super::{Task, TaskId, TaskState, Worktrees};
    use crate::event::IssueChange;
    use crate::limit_wait::LimitWait;
    use crate::queue::{Priority, PrioritySource};
    use crate::retry::auto::AutoRetries;

    /// A task in `state` of which nothing else is known.
    pub(crate) fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(1).unwrap(),
            branch: "nook/1".to_owned(),
            worktree: PathBuf::from("/w"),
            state,
            reason: "test".to_owned(),
            state_event: 1,
            run_event: 1,
            runs: 1,
            checks_passed: None,
            prompt: None,
            has_own_prompt: false,
            state_since: UNIX_EPOCH,
            running_check: None,
            waiting_check: None,
            previous_state: None,
            before_resume: None,
            commit: None,
            is_uncommitted: false,
            was_uncommitted: false,
            by_hand: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            closing: None,
            dropped_by: None,
            rule_retries: Box::default(),
            interactive: false,
            talks: false,
            scope: Vec::new(),
            reach: None,
            after: Vec::new(),
            blocked_by: Vec::new(),
            held_back_by: Vec::new(),
            earlier: Vec::new(),
            update_conflict: None,
            taken_in: Vec::new(),
            priority: Priority::Normal,
            priority_from: PrioritySource::Person,
            turn: None,
            issue: None,
            by_label: false,
            by_lead: None,
            issue_change: IssueChange::default(),
            given_title: None,
            from_file: None,
            agent: None,
            note: None,
            account: None,
            stopped_at_limit: None,
            retries: AutoRetries::default(),
            limit_wait: LimitWait::default(),
            start_failed: None,
            activity: None,
            no_room: None,
            queue_hold: None,
            rule_put_off: None,
            stopped_by: None,
            not_closed: None,
            conflicts: None,
            worktrees: Worktrees::default(),
        }
    }
}

#[cfg(test)]
mod tests;
