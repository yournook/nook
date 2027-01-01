//! The issues with the label of a project, as clients see them.

use std::fmt;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IssueRef {
    /// As `owner/name`, or `None` if it is in the same one.
    pub repository: Option<String>,
    pub number: u64,
}

impl fmt::Display for IssueRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let repository = self.repository.as_deref().unwrap_or_default();
        write!(f, "{repository}#{}", self.number)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownIssueState {
    #[default]
    Open,
    /// What it asks for is done.
    Closed,
    /// It is closed as not planned or as a duplicate.
    NotPlanned,
    /// It was deleted or moved.
    Gone,
}

/// An issue with the label that has no task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    pub number: u64,
    pub title: String,
    pub reason: String,
    /// It gets a task once a person has agreed to its text, with
    /// [`Request::AgreeToIssue`](crate::protocol::Request::AgreeToIssue).
    pub needs_agreement: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSync {
    pub repository: Option<String>,
    pub label: String,
    /// When all of them were read last.
    #[serde(rename = "last_read_ms", with = "unix_millis::optional")]
    pub last_read: Option<SystemTime>,
    /// This is `None` if everything could be read the last time.
    pub problem: Option<String>,
    /// Why no issue gets a task at all, such as because of an old Git. This is `None` if nothing is
    /// in the way, or if no issue is ready for one.
    // An earlier version of Nook has stored it without this.
    #[serde(default)]
    pub no_tasks: Option<String>,
    pub left_out: Vec<LeftOut>,
    /// Issues or tasks that would wait for each other, such as `#1 needs #2 needs #1`. What their
    /// tasks wait for stays as it was.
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
