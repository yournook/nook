//! What is different in a file of tasks that was given before.
//!
//! Each task from a file has the path of the file and its entry recorded, and only that says that
//! it belongs there. The entry of a task is the one with the same name. Without a name, it is one
//! that has not changed at all, because nothing else tells which one it is.
//!
//! An entry is compared with what the file said before, and not with the task. So what a person
//! changed about the task by hand stays, unless the file says something new about it. The
//! difference shows what the task has now, because that is what gets lost.

use serde::{Deserialize, Serialize};

use crate::scheduler::PlannedTask;
use crate::task::{Task, TaskId};

pub mod event;

/// The file that a client has the tasks of a request from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GivenFile {
    /// Its path from the root of the repository, by which it is found again.
    pub path: String,
    /// Creates every task again, also if the file was given before. The earlier tasks stay as
    /// they are, and the file does not change them anymore.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    /// Whether the file has a mistake because of which nobody knows the task of an entry, see
    /// `TaskFile::is_unclear`. A task can look as if its entry was gone then, so nothing is said
    /// about those that wait for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_unclear: bool,
    /// The difference that the user agreed to. Nothing is changed if it is another one by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<Vec<Step>>,
}

impl GivenFile {
    /// Whether the user agreed to a difference that drops tasks.
    #[must_use]
    pub fn drops(&self) -> bool {
        let mut steps = self.seen.iter().flatten();
        steps.any(|step| step.what == What::Drop)
    }
}

/// Where a task comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromFile {
    /// As in [`GivenFile`].
    pub path: String,
    /// How often all tasks of the file had been created then, counted from 1. Only those of the
    /// last time belong to it.
    pub round: u32,
    /// What the file said about the task last.
    pub entry: PlannedTask,
}

/// How a person finds the entry of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceInFile {
    /// As in [`GivenFile`].
    pub path: String,
    /// The name in the file.
    pub name: Option<String>,
}

impl From<FromFile> for PlaceInFile {
    fn from(from: FromFile) -> Self {
        Self {
            path: from.path,
            name: from.entry.name,
        }
    }
}

/// What a file means for one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub what: What,
    /// `None` for one that is created.
    pub task: Option<TaskId>,
    /// The name in the file.
    pub name: Option<String>,
    pub title: String,
    /// What the file says about it that it did not say before. Empty for a task that is created,
    /// and for one that the file does not have anymore.
    pub fields: Vec<FieldChange>,
}

/// What happens to the task of a [`Step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Create,
    Change,
    /// The file does not have it anymore.
    Drop,
    /// A run of it has begun, or it was dropped and retried, so it stays as it is.
    KeepStarted,
    /// It was closed, so it stays as it is.
    KeepClosed,
}

/// A key of an entry whose value is another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldChange {
    pub key: Key,
    /// What the task has now, if a person can change that by hand, and otherwise what the file
    /// said before. `None` if there was nothing.
    pub from: Option<String>,
    /// What the file says now.
    pub to: Option<String>,
}

/// What an entry can say about a task, besides its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Key {
    Prompt,
    Issue,
    After,
    Priority,
    Agent,
    Scope,
    Branch,
    Title,
}

impl Step {
    pub fn new(
        what: What,
        task: Option<&Task>,
        entry: &PlannedTask,
        fields: Vec<FieldChange>,
    ) -> Self {
        Self {
            what,
            task: task.map(|task| task.id),
            name: entry.name.clone(),
            title: task.map_or_else(|| title_of(entry), Task::title),
            fields,
        }
    }

    /// Whether the task gets what the entry says under one of `keys`, because it is created or
    /// because that has changed.
    #[must_use]
    pub fn sets(&self, keys: &[Key]) -> bool {
        match self.what {
            What::Create => true,
            What::Change => self.fields.iter().any(|field| keys.contains(&field.key)),
            What::Drop | What::KeepStarted | What::KeepClosed => false,
        }
    }

    /// Whether the task stays as it is, whatever the entry says.
    #[must_use]
    pub fn keeps(&self) -> bool {
        matches!(self.what, What::KeepStarted | What::KeepClosed)
    }

    /// Whether the branch of the task gets a new name because of `entry`. If the file names none,
    /// the name comes from the issue.
    #[must_use]
    pub fn names_branch(&self, entry: &PlannedTask) -> bool {
        self.sets(&[Key::Branch]) || (entry.branch.is_none() && self.sets(&[Key::Issue]))
    }
}

/// What the task of `entry` will be about, as far as the file alone says it.
#[must_use]
pub fn title_of(entry: &PlannedTask) -> String {
    if let Some(title) = &entry.title {
        return title.as_str().to_owned();
    }
    let mut lines = entry.prompt.iter().flat_map(|prompt| prompt.lines());
    let first = lines.find(|line| !line.trim().is_empty());
    let issue = || format!("issue #{}", entry.issue.unwrap_or_default());
    first.map_or_else(issue, |line| line.trim().to_owned())
}
