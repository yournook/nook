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

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::task::{TaskId, TaskState};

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
    /// The name of the agent in `nook.toml`. `None` in events older than this
    /// field, whose tasks run with the default agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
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
}

/// The data of [`Event::CheckResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// The name of the check.
    pub name: String,
    /// How the check ended.
    pub outcome: CheckOutcome,
    /// The exit code, if the check exited on its own.
    pub exit_code: Option<i32>,
    /// How long the check ran, to the millisecond.
    #[serde(rename = "duration_ms", with = "millis")]
    pub duration: Duration,
    /// The commit the check ran against.
    pub commit: String,
    /// The commit the configuration was read from. Older events call it
    /// `base_commit`.
    #[serde(alias = "base_commit")]
    pub config_commit: String,
    /// A hash of the environment the check ran with.
    pub env_hash: String,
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

/// The data of [`Event::AgentPrompted`].
///
/// `nook.toml` can change while a task is queued, so the text is known only
/// once the task has left the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPrompted {
    /// The name of the agent in `nook.toml`.
    pub agent: String,
    /// The whole text: the `prompt` of the agent with what the user wrote in
    /// place of `{task}`.
    pub prompt: String,
}

/// An event as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedEvent {
    /// The position of the event among all events of the project, from 1.
    pub seq: u64,
    /// The task the event belongs to.
    pub task: TaskId,
    /// When the event was recorded, to the millisecond.
    pub recorded_at: SystemTime,
    /// The event.
    pub event: Event,
}

/// Stores a [`Duration`] as a whole number of milliseconds.
mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        duration: &Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }
}
