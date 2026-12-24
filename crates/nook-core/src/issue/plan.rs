//! What a person sees of the issues that they chose before a task is made of each.

use serde::{Deserialize, Serialize};

use super::Issue;
use crate::dependency::Blocker;

/// An open issue that a task can start from. One of the answer to
/// [`Request::PlanIssues`](crate::protocol::Request::PlanIssues).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedIssue {
    /// The issue as GitHub has it now. An agent gets [`Issue::text`] of it.
    #[serde(flatten)]
    pub issue: Issue,
    /// The login of its author.
    pub author: String,
    /// Whether the author is a member of the repository. In a public one, anybody else can
    /// write an issue, too.
    pub is_by_member: bool,
    /// The issues that have to be closed before it can be worked on, with what became of
    /// each. Those that were closed are there, too.
    pub blocked_by: Vec<Blocker>,
}
