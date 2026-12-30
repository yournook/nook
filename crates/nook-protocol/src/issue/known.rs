//! What clients see of what Nook knows about the issues with the label of a project.

use std::fmt;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;

/// Another issue that an issue names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IssueRef {
    /// `owner/name` of its repository, or `None` if it is in the same one.
    pub repository: Option<String>,
    /// Its number in that repository.
    pub number: u64,
}

impl fmt::Display for IssueRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let repository = self.repository.as_deref().unwrap_or_default();
        write!(f, "{repository}#{}", self.number)
    }
}

/// What became of an issue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownIssueState {
    /// It is open.
    #[default]
    Open,
    /// It is closed, and what it asks for is done.
    Closed,
    /// It is closed as not planned or as a duplicate, so nobody did what it asks for.
    NotPlanned,
    /// GitHub does not have it any more under this number: it was deleted or moved.
    Gone,
}

/// An issue with the label that has no task, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// Its number in the repository.
    pub number: u64,
    /// Its title, on one line.
    pub title: String,
    /// Why it has no task.
    pub reason: String,
    /// Whether it gets one once a person has agreed to its text, with
    /// [`Request::AgreeToIssue`](crate::protocol::Request::AgreeToIssue).
    pub needs_agreement: bool,
}

/// How far Nook has read the issues of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSync {
    /// `owner/name` of the repository that they are from, once it is known.
    pub repository: Option<String>,
    /// The label that they have.
    pub label: String,
    /// When all of them were read last.
    #[serde(rename = "last_read_ms", with = "unix_millis::optional")]
    pub last_read: Option<SystemTime>,
    /// Why something could not be read the last time, or `None` if everything was.
    pub problem: Option<String>,
    /// Why no issue gets a task at all, such as because of an old Git, although the issues were
    /// read. `None` if nothing is in the way, or if no issue is ready for one.
    // An earlier version of Nook has stored it without this.
    #[serde(default)]
    pub no_tasks: Option<String>,
    /// The issues that would have a task if nothing kept them from it.
    pub left_out: Vec<LeftOut>,
    /// The circles in which issues or tasks would wait for each other, such as `#1 needs #2
    /// needs #1`. What their tasks wait for stays as it was.
    pub circles: Vec<String>,
}

impl IssueSync {
    #[must_use]
    pub fn new(label: String) -> Self {
        Self {
            repository: None,
            label,
            last_read: None,
            problem: None,
            no_tasks: None,
            left_out: Vec::new(),
            circles: Vec::new(),
        }
    }
}
