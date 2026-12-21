//! Tasks: one run of a coding agent on its own branch and worktree.

mod error;
pub(crate) mod event;
pub(crate) mod protocol;

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::SystemTime;

pub use error::TaskError;
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{CheckStarted, CheckWaiting, PullRequest, PushFailed};
use crate::issue::Issue;
use crate::pull_request::{PullRequestStatus, PullRequestUnreachable};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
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
    /// The user gave the task up. Its worktree is removed and its branch kept, so
    /// that it can run again.
    Dropped,
    /// Its pull request was merged on GitHub. Its worktree is removed, and so is its local
    /// branch if the pull request had all of it.
    Merged,
}

impl TaskState {
    pub(crate) const ALL: [Self; 11] = [
        Self::Queued,
        Self::Preparing,
        Self::Running,
        Self::Verifying,
        Self::NeedsReview,
        Self::Passed,
        Self::Failed,
        Self::Error,
        Self::Cleaned,
        Self::Dropped,
        Self::Merged,
    ];

    /// Whether the task has ended, so that nothing more happens to it unless
    /// the user decides about it, runs it or its checks again, or closes it.
    #[must_use]
    pub fn is_finished(self) -> bool {
        match self {
            Self::Queued | Self::Preparing | Self::Running | Self::Verifying => false,
            Self::NeedsReview
            | Self::Passed
            | Self::Failed
            | Self::Error
            | Self::Cleaned
            | Self::Dropped
            | Self::Merged => true,
        }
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
        match self {
            Self::Queued => "queued",
            Self::Preparing => "preparing",
            Self::Running => "running",
            Self::Verifying => "verifying",
            Self::NeedsReview => "needs_review",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Error => "error",
            Self::Cleaned => "cleaned",
            Self::Dropped => "dropped",
            Self::Merged => "merged",
        }
    }
}

impl fmt::Display for TaskState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The error returned when a string is not the name of a [`TaskState`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown task state {0:?}")]
pub struct UnknownTaskState(String);

impl FromStr for TaskState {
    type Err = UnknownTaskState;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|state| state.as_str() == name)
            .ok_or_else(|| UnknownTaskState(name.to_owned()))
    }
}

impl ToSql for TaskState {
    fn to_sql(&self, assign: Assign) -> rusqlite::Result<()> {
        self.as_str().to_sql(assign)
    }
}

impl FromSql for TaskState {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value
            .as_str()?
            .parse()
            .map_err(|error| FromSqlError::Other(Box::new(error)))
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
        let invalid = |reason: &'static str| {
            Error::from(TaskError::InvalidTaskTitle {
                title: title.to_owned(),
                reason,
            })
        };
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

/// The current state of a task, as derived from its events.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// When the task was created.
    pub created_at: SystemTime,
    /// What the agent is asked to do. `None` for a task recorded without a
    /// prompt.
    pub prompt: Option<String>,
    /// Whether the user talks to the agent on a terminal.
    pub interactive: bool,
    /// When the task entered its current state.
    pub state_since: SystemTime,
    /// The state before the current one, or `None` for a task that has only
    /// been created.
    pub previous_state: Option<TaskState>,
    /// The check that runs now, if one does. Only a Verifying task has one.
    pub running_check: Option<CheckStarted>,
    /// The check that waits for that of another task, if one does. A task has never
    /// both this and a `running_check`.
    pub waiting_check: Option<Box<CheckWaiting>>,
    /// The commit with the changes of the task, or `None` as long as there is none
    /// and if nothing changed.
    pub commit: Option<String>,
    /// The pull request that Nook opened for the task, if it did.
    pub pull_request: Option<PullRequest>,
    /// What GitHub said about that pull request last, if it was asked already.
    pub pull_request_status: Option<PullRequestStatus>,
    /// Why that is old, if GitHub does not answer anymore.
    pub pull_request_unreachable: Option<PullRequestUnreachable>,
    /// Why Nook did not push the commit on its own, if it tried and failed.
    pub push_failed: Option<PushFailed>,
    /// The issue that the user started the task from, as they read it.
    pub issue: Option<Issue>,
    /// The title that the user gave the task, if they did. [`Task::title`] is never
    /// missing.
    pub given_title: Option<TaskTitle>,
    /// The first line of the last note that an agent left, until a person decides about
    /// the task.
    pub note: Option<String>,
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
}

#[cfg(test)]
mod tests {
    use super::{LONGEST_TITLE, TaskState, TaskTitle};

    #[test]
    fn state_names_round_trip() {
        for state in TaskState::ALL {
            assert_eq!(state.as_str().parse::<TaskState>(), Ok(state));
            assert_eq!(
                serde_json::to_value(state).unwrap(),
                serde_json::Value::from(state.as_str())
            );
        }
        assert!("Running".parse::<TaskState>().is_err());
    }

    #[test]
    fn a_title_is_one_line_that_github_takes() {
        let title = |text: &str| text.parse::<TaskTitle>().map(String::from);
        assert_eq!(title(" Add \"it\" ").unwrap(), "Add \"it\"");
        let longest = "é".repeat(LONGEST_TITLE);
        assert_eq!(title(&longest).unwrap(), longest);
        for invalid in ["", " \n", "Two\nlines", "\u{1b}[31mRed", &(longest + "é")] {
            assert!(title(invalid).is_err(), "{invalid:?}");
        }
    }
}
