//! What a client asks for when it wants a new task.

use crate::issue::Issue;
use crate::pattern::PathPattern;
use crate::project::ProjectName;

#[cfg(doc)]
use crate::protocol::Request;
use crate::queue::Priority;
use crate::task::{TaskId, TaskTitle};
use serde::{Deserialize, Serialize};

/// What the agent of a new task is started for. In [`Request::Run`] it is the field
/// `prompt` or the field `conversation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "WorkFields")]
pub enum Work {
    /// To do what the user wrote on its own.
    Prompt(String),
    /// To talk to the user on a terminal, which [`Request::Attach`] gives access to,
    /// perhaps about what the user wrote first.
    Conversation(Option<String>),
}

/// The fields of [`Work`] as a request has them: exactly one of the two.
#[derive(Deserialize)]
struct WorkFields {
    prompt: Option<String>,
    /// There if the field is, also if it is `null`.
    #[serde(default, deserialize_with = "present")]
    conversation: Option<Talk>,
}

/// The field `conversation`: what the user wrote first, if anything.
#[derive(Deserialize)]
#[serde(transparent)]
struct Talk(Option<String>);

fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Talk>, D::Error> {
    Talk::deserialize(deserializer).map(Some)
}

impl TryFrom<WorkFields> for Work {
    type Error = &'static str;

    fn try_from(fields: WorkFields) -> Result<Self, Self::Error> {
        match (fields.prompt, fields.conversation) {
            (Some(prompt), None) => Ok(Self::Prompt(prompt)),
            (None, Some(Talk(prompt))) => Ok(Self::Conversation(prompt)),
            (None, None) => Err("a task needs a `prompt` or a `conversation`"),
            (Some(_), Some(_)) => Err("a task has a `prompt` or a `conversation`, not both"),
        }
    }
}

/// What a client asks for when it creates a task, with [`Request::Run`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTask {
    /// The project to run the task in.
    pub project: ProjectName,
    /// The name of the branch to create. If it is missing, the branch is named after
    /// the title of the issue, or after the ID of the task if there is no issue, with a
    /// number after it if that name is taken. After the ID it is `nook/<id>`, or `nook-<id>`
    /// if a branch `nook` is in the way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The name of a configured agent, or the first one if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the task is expected to change. A change of another one makes its
    /// risk high, and it waits while a task runs that may change the same ones, see
    /// [`crate::hold`]. Neither is so if it is empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    #[serde(flatten)]
    pub work: Work,
    /// The issue that the user started the task from, as they read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// The title of the pull request and the commits, or the first line of the prompt if
    /// missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    /// The tasks of the project that have to be done, which is Passed or Merged, before
    /// this one starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    /// How much the user wants it to start before others.
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
}

impl NewTask {
    /// A task of `project` for `work`, with nothing else given.
    #[must_use]
    pub fn new(project: ProjectName, work: Work) -> Self {
        Self {
            project,
            branch: None,
            agent: None,
            scope: Vec::new(),
            work,
            issue: None,
            title: None,
            after: Vec::new(),
            priority: Priority::Normal,
        }
    }
}
