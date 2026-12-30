//! What a client asks for when it wants several tasks that can need each other, and what can be
//! wrong with it.

use std::fmt;

use crate::issue::Issue;
use crate::pattern::PathPattern;

#[cfg(doc)]
use crate::protocol::Request;
use crate::queue::Priority;
use crate::status::TaskReport;
use crate::task::{TaskId, TaskTitle};
use serde::{Deserialize, Serialize};

/// One of the tasks that a client asks for with [`Request::RunAll`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTask {
    /// What the others in the list call it. The task of a [file](crate::file_plan::GivenFile) is
    /// found again by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the agent is asked to do. With an `issue`, it comes after the text of that, and
    /// can be missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The number of the issue on GitHub that the task starts from. The daemon reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<u64>,
    /// The `issue` as the person has read it, if they did. It is a mistake if its text is
    /// another one by now, so that no agent gets a text that they have not seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<Issue>,
    /// What has to be done before it starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<Needed>,
    /// As in [`NewTask`](super::NewTask), and so are the others below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
}

/// A task that one of the list needs: a number or a string in JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Needed {
    /// One that exists already.
    Task(TaskId),
    /// The one with this name in the list.
    Name(String),
}

/// Writes it as the file does.
impl fmt::Display for Needed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Task(id) => id.fmt(f),
            Self::Name(name) => write!(f, "{name:?}"),
        }
    }
}

/// Why none of the tasks can be created. There can be several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mistake {
    /// The place in the list of the task that it is about, from 0. The place after the last one
    /// if it is about a task that is not in the list.
    pub task: usize,
    pub field: Field,
    /// A sentence for a person.
    pub message: String,
}

/// The field of a [`PlannedTask`] that a mistake is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Name,
    Prompt,
    Issue,
    /// The one at this place in `after`, from 0.
    After(usize),
    Branch,
    Agent,
}

/// A task that was created, or how it would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestedTask {
    #[serde(flatten)]
    pub task: TaskReport,
    /// Its title, as [`Task::title`](crate::task::Task::title) gives it.
    pub title: String,
    /// Whether it is from an issue that is closed.
    pub is_issue_closed: bool,
}
