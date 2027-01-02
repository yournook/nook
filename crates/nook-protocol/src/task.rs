use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::SystemTime;

use nook_agent::ReachedLimit;
use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::account::AccountId;
use crate::activity::Activity;
use crate::by_hand::ByHand;
use crate::dependency::{Blocker, Holder};
use crate::earlier::Earlier;
use crate::event::{
    CheckStarted, CheckWaiting, IssueChange, PullRequest, PushFailed, StartConflict, StartFailed,
    UpdateConflict, unix_millis,
};
use crate::hold::Hold;
use crate::issue::Issue;
use crate::limit_wait::LimitWait;
use crate::open_terminal;
use crate::pattern::PathPattern;
use crate::protocol::NoRoom;
use crate::pull_request::{
    self, Merging, Problem, PullRequestStatus, PullRequestUnreachable, Readiness,
};
use crate::queue::{Priority, PrioritySource, Turn};
use crate::retry::auto::AutoRetries;
use crate::tokens::TokensSoFar;

pub use lost_conversation::BeforeResume;
pub use needs::{Need, NotClosed};
pub use progress::{Progress, Sign};
pub use seen::Seen;
pub use stopped_by::StoppedBy;
pub use tried::Tried;

pub mod event;
pub mod fold;
mod lost_conversation;
mod needs;
mod possible;
mod progress;
mod seen;
mod stopped_by;
mod tried;

/// Sequential per project, starting at 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct TaskId(pub u64);

impl TaskId {
    /// 0 is never a task ID.
    #[must_use]
    pub fn new(id: u64) -> Option<Self> {
        (id != 0).then_some(Self(id))
    }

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

/// The names, which are also the serde names, are stored in the database, so they must never
/// change.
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
    /// A task that it needs is not done.
    Waiting,
    /// The concurrency limit is reached.
    Queued,
    /// Creating the worktree and running setup.
    Preparing,
    Running,
    /// The agent has exited; committing changes and running checks.
    Verifying,
    /// No check failed, but a signal was found.
    NeedsReview,
    /// All checks passed and no signal was found, or the user approved the task.
    Passed,
    /// A check failed or timed out, or the user rejected the task.
    Failed,
    /// Something other than a check went wrong.
    Error,
    /// The user removed the worktree.
    Cleaned,
    /// The user gave the task up, or Nook did before it started, because its issue was closed or
    /// lost the label. Its branch is kept, so that it can run again.
    Dropped,
    /// Its pull request was merged on GitHub. Its local branch is removed if the pull request had
    /// all of it.
    Merged,
}

impl TaskState {
    /// Nothing more happens to it unless the user decides about it, runs it or its checks again, or
    /// closes it.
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

    #[must_use]
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Waiting | Self::Queued)
    }

    /// A task that needs it can start.
    #[must_use]
    pub fn is_done(self) -> bool {
        matches!(self, Self::Passed | Self::Merged)
    }

    /// [`Task::takes_slot`] says whether it then takes one of the slots.
    #[must_use]
    pub fn is_active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running | Self::Verifying)
    }

    /// It no longer holds its branch and its worktree.
    #[must_use]
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Cleaned | Self::Dropped | Self::Merged)
    }

    /// Nothing that Nook does by itself makes such a task pass anymore, so what waits for it needs
    /// a person.
    #[must_use]
    pub fn is_given_up(self) -> bool {
        matches!(self, Self::Cleaned | Self::Dropped)
    }

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Waiting => say!("waiting"),
            Self::Queued => say!("queued"),
            Self::Preparing => say!("preparing"),
            Self::Running => say!("running"),
            Self::Verifying => say!("verifying"),
            Self::NeedsReview => say!("needs review"),
            Self::Passed => say!("passed"),
            Self::Failed => say!("failed"),
            Self::Error => say!("error"),
            Self::Cleaned => say!("cleaned"),
            Self::Dropped => say!("dropped"),
            Self::Merged => say!("merged"),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// The longest title that GitHub takes, in characters.
const LONGEST_TITLE: usize = 256;

/// It is one line that is not blank, without control characters, and short enough for GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TaskTitle(String);

impl TaskTitle {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitStop {
    #[serde(flatten)]
    pub limit: ReachedLimit,
    /// `None` for the one that every agent finds by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// What the agent told about its usage before that is old.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// Whether a task in Error is there because of the limit. A later run can end for another
    /// reason before its agent starts. A conversation in which nothing happened does not count as
    /// an end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_last_end: bool,
}

/// [`fold`] derives it from the events of the task.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the task"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub branch: String,
    pub worktree: PathBuf,
    pub state: TaskState,
    pub reason: String,
    /// If it is in Error and that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<StoppedBy>,
    /// `None` if the user started a conversation without a prompt.
    pub prompt: Option<String>,
    /// A person changed the prompt before the task started, so a later change of its issue leaves
    /// it alone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_own_prompt: bool,
    pub interactive: bool,
    /// Whether the last run is a conversation, also while its gates run. It takes no slot.
    pub talks: bool,
    /// Empty if the user named none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// Those that the user named. The task also needs those of `blocked_by`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// The issues that block that of the task on GitHub, or did when it started. Only a task that a
    /// label made has some.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Blocker>,
    /// The tasks that a Waiting task needs and that are not done. No event says it: it comes from
    /// the other tasks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_back_by: Vec<Holder>,
    /// Those whose changes its branch has, with what became of them since.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Earlier>,
    /// It keeps newer changes of those tasks out of the branch, until it is solved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_conflict: Option<Box<UpdateConflict>>,
    /// [`Task::effective_priority`] is the one that counts.
    pub priority: Priority,
    pub priority_from: PrioritySource,
    /// If the task waits to start.
    pub turn: Option<Box<Turn>>,
    /// In milliseconds since the epoch.
    #[serde(rename = "state_since_ms", with = "unix_millis")]
    pub state_since: SystemTime,
    /// The event with which it did.
    pub state_event: u64,
    /// The event that asked for its last run: its creation, or the change with which the run began
    /// or began to wait.
    pub run_event: u64,
    /// It counts the run that is to come, each recheck, each retry, and each conversation, also if
    /// nothing happened in it.
    pub runs: u32,
    /// How many of the last `runs` nook began by itself, after the last one that a person or a lead
    /// began.
    #[serde(default)]
    pub unasked_runs: u32,
    /// `None` for a task that has only been created.
    pub previous_state: Option<TaskState>,
    /// What it was when the user resumed it, as long as that run goes on, and after it if the
    /// conversation could not go on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_resume: Option<Box<BeforeResume>>,
    /// Only a Verifying task has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_check: Option<CheckStarted>,
    /// It waits for that of another task. A task has never both this and a `running_check`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_check: Option<Box<CheckWaiting>>,
    /// About the checks since they began last. `None` if none has ended.
    pub checks_passed: Option<bool>,
    /// The last step that ran is a gate, and its end was not recorded, also if the task is in
    /// another state by now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gate_cut_off: bool,
    /// `None` as long as there is none and if nothing changed.
    pub commit: Option<String>,
    /// What its branch has besides what Nook recorded, if the task has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_hand: Option<Box<ByHand>>,
    pub pull_request: Option<PullRequest>,
    pub pull_request_status: Option<PullRequestStatus>,
    /// If GitHub does not answer anymore.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// If Nook tried to push on its own and failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push_failed: Option<PushFailed>,
    /// Its pull request was closed without a merge, and no person has decided yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed_undecided: bool,
    /// [`Task::merge_by_nook`] says what follows from it.
    #[serde(default, skip_serializing_if = "Merging::is_empty")]
    pub merging: Box<Merging>,
    /// As the agent gets it.
    pub issue: Option<Issue>,
    pub by_label: bool,
    pub issue_change: IssueChange,
    /// [`Task::title`] is never missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub given_title: Option<TaskTitle>,
    /// That of its last run that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The first line of the last one, until a person decides about the task.
    pub note: Option<String>,
    /// That of its last agent, or `None` for the one that every agent finds by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// It stays until an agent of the task ends in another way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_at_limit: Option<LimitStop>,
    #[serde(default, skip_serializing_if = "AutoRetries::is_empty")]
    pub retries: AutoRetries,
    /// Since the last run began, if there was something that it could help with.
    /// [`Task::did_not_help`] says whether it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried: Option<Tried>,
    /// [`Task::next_start`] says when nook resumes it by itself.
    #[serde(default, skip_serializing_if = "LimitWait::is_empty")]
    pub limit_wait: LimitWait,
    /// If Nook tried to start it by itself and failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_failed: Option<StartFailed>,
    /// Those of all its agents so far.
    #[serde(default, skip_serializing_if = "TokensSoFar::is_empty")]
    pub tokens: Box<TokensSoFar>,
    /// No event says it: only the daemon that runs the agent or the check knows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
    /// Only a client that follows the project knows it, see
    /// [`LiveTasks`](crate::subscription::LiveTasks).
    #[serde(skip)]
    pub no_room: Option<Box<NoRoom>>,
    /// What holds back every queued task now, or an automatic retry, also if it is not queued yet.
    /// Only a client that follows the project knows it.
    #[serde(skip)]
    pub queue_hold: Option<Box<Hold>>,
    /// Nook tries again to close it. Only a client that follows the project knows it.
    #[serde(skip)]
    pub not_closed: Option<NotClosed>,
    /// Whether the terminal of a person is open in its worktree. Only the daemon knows it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_terminal: bool,
    /// Why Nook could not merge it by itself when it tried last. It tries again. Only a client
    /// that follows the project knows it.
    #[serde(skip)]
    pub not_merged: Option<Box<str>>,
    /// Only a client that follows the project knows it.
    #[serde(skip)]
    pub project_is_stopped: bool,
}

impl Task {
    /// What a list says before the reason of the state: what somebody did by hand, and whether a
    /// terminal is open.
    #[must_use]
    pub fn before_the_reason(&self) -> Option<String> {
        open_terminal::before_the_reason(self.by_hand.as_deref(), self.has_terminal)
    }

    /// In one line: the title that the user gave it, or else the first line of the prompt that is
    /// not blank, or else the branch.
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

    /// It has nothing in git and nobody has seen its prompt. One that waits to run again has a
    /// worktree.
    #[must_use]
    pub fn never_ran(&self) -> bool {
        self.state.is_pending() && self.runs == 1
    }

    /// The labels change the priority until the first run, unless a person sets it before.
    #[must_use]
    pub fn follows_priority(&self) -> bool {
        self.priority_from == PrioritySource::Labels && self.never_ran()
    }

    #[must_use]
    pub fn effective_priority(&self) -> Priority {
        let taken_over = self.turn.as_ref().and_then(|turn| turn.taken_over);
        taken_over.map_or(self.priority, |taken_over| taken_over.priority)
    }

    /// As long as there is one, the task needs a person.
    #[must_use]
    pub fn stuck_behind(&self) -> &[Holder] {
        self.turn.as_ref().map_or(&[], |turn| &turn.stuck_behind)
    }

    #[must_use]
    pub fn same_files(&self) -> &[TaskId] {
        self.turn.as_ref().map_or(&[], |turn| &turn.same_files)
    }

    #[must_use]
    pub fn conflict(&self) -> Option<&StartConflict> {
        self.turn.as_ref()?.conflict.as_deref()
    }

    /// See [`Turn::open_conflict`].
    #[must_use]
    pub fn open_conflict(&self) -> Option<&StartConflict> {
        self.turn.as_ref()?.open_conflict(&self.held_back_by)
    }

    #[must_use]
    pub fn takes_slot(&self) -> bool {
        self.state.is_active() && !self.talks
    }

    /// A task in which nothing runs has no activity, also if it ended after somebody looked.
    pub fn tell(&mut self, activity: Option<Activity>) {
        let runs = self.state == TaskState::Running || self.running_check.is_some();
        self.activity = activity.filter(|_| runs);
    }

    #[must_use]
    pub fn waits_for_user(&self) -> bool {
        self.activity
            .is_some_and(|activity| activity.waits_for_user)
    }

    /// The agent can fix a gate, unless a person rejected the task, its pull request, or a conflict
    /// with newer changes that it needs. [`crate::fix`] says what.
    #[must_use]
    pub fn can_be_fixed(&self) -> bool {
        match self.verdict_state() {
            TaskState::NeedsReview | TaskState::Passed if self.update_conflict.is_some() => true,
            TaskState::Failed => self.rejection().is_none(),
            TaskState::Passed => {
                let problems = self.pull_request_problems();
                { problems.iter() }.any(|problem| {
                    !matches!(problem, Problem::Merged | Problem::TakenOutOfQueue(_))
                })
            }
            _ => false,
        }
    }

    /// The most important reason first. A merge is none as long as only the first try to close the
    /// task failed, see [`NotClosed::MayPass`].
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

    #[must_use]
    pub fn pull_request_readiness(&self) -> Readiness<'_> {
        self.readiness_on_github().with(self.merger().as_ref())
    }

    /// Without who merges it.
    pub(crate) fn readiness_on_github(&self) -> Readiness<'_> {
        pull_request::readiness(
            self.state,
            self.commit.as_deref(),
            self.pull_request.as_ref(),
            self.pull_request_status.as_ref(),
        )
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{Task, TaskId, TaskState};
    use crate::event::IssueChange;
    use crate::limit_wait::LimitWait;
    use crate::queue::{Priority, PrioritySource};
    use crate::retry::auto::AutoRetries;
    use std::path::PathBuf;
    use std::time::UNIX_EPOCH;

    #[must_use]
    pub fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(1).unwrap(),
            branch: "nook/1".to_owned(),
            worktree: PathBuf::from("/w"),
            state,
            reason: "test".to_owned(),
            state_event: 1,
            run_event: 1,
            runs: 1,
            unasked_runs: 0,
            checks_passed: None,
            gate_cut_off: false,
            prompt: None,
            has_own_prompt: false,
            state_since: UNIX_EPOCH,
            running_check: None,
            waiting_check: None,
            previous_state: None,
            before_resume: None,
            commit: None,
            by_hand: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            closed_undecided: false,
            merging: Box::default(),
            interactive: false,
            talks: false,
            scope: Vec::new(),
            after: Vec::new(),
            blocked_by: Vec::new(),
            held_back_by: Vec::new(),
            earlier: Vec::new(),
            update_conflict: None,
            priority: Priority::Normal,
            priority_from: PrioritySource::Person,
            turn: None,
            issue: None,
            by_label: false,
            issue_change: IssueChange::default(),
            given_title: None,
            agent: None,
            note: None,
            account: None,
            stopped_at_limit: None,
            retries: AutoRetries::default(),
            tried: None,
            limit_wait: LimitWait::default(),
            start_failed: None,
            activity: None,
            no_room: None,
            queue_hold: None,
            stopped_by: None,
            not_closed: None,
            has_terminal: false,
            tokens: Box::default(),
            not_merged: None,
            project_is_stopped: false,
        }
    }
}

#[cfg(test)]
mod tests;
