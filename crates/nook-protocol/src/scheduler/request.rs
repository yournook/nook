use crate::issue::Issue;
use crate::pattern::PathPattern;
use crate::project::ProjectName;

#[cfg(doc)]
use crate::protocol::Request;
use crate::queue::Priority;
use crate::task::{TaskId, TaskTitle};
use serde::{Deserialize, Serialize};

/// In [`Request::Run`] it is the field `prompt` or the field `conversation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "WorkFields")]
pub enum Work {
    Prompt(String),
    /// On a terminal, which [`Request::Attach`] gives access to, perhaps about what the user wrote
    /// first.
    Conversation(Option<String>),
}

/// Exactly one of the two is there.
#[derive(Deserialize)]
struct WorkFields {
    prompt: Option<String>,
    /// There if the field is, also if it is `null`.
    #[serde(default, deserialize_with = "present")]
    conversation: Option<Talk>,
}

/// What the user wrote first, if anything.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewTask {
    pub project: ProjectName,
    /// If missing, the branch is named after the title of the issue, or else `nook/<id>`, or
    /// `nook-<id>` if a branch `nook` is in the way. A number follows if the name is taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The first configured one if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The files that the task is expected to change. A change of another one makes its risk high,
    /// and it waits while a task runs that may change the same ones, see [`crate::hold`]. If empty,
    /// neither is so.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    #[serde(flatten)]
    pub work: Work,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    /// For the pull request and the commits, or the first line of the prompt if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    /// They have to be done, which is Passed or Merged, before this one starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskId>,
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
    /// Nook does not merge it by itself until a person lets it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub holds_merge: bool,
}

impl NewTask {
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
            holds_merge: false,
        }
    }
}
