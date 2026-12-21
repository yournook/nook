//! What is recorded about a retry.

use serde::{Deserialize, Serialize};

use crate::fix::Fault;

/// What a person asked for when they retried a task or started a conversation about
/// it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    /// What the person wrote for the retry, without what they asked for before, which the
    /// agent gets too. If they wrote nothing, what they wrote for the task. For a
    /// conversation, what the last run was asked to do. `None` if that is nothing, as an
    /// interactive task can be started without a prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The name of the agent of this run.
    pub agent: String,
    /// Whether the user talks to the agent in this run. `None` in events older than
    /// this field, whose run is like the one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<bool>,
    /// What the agent is to fix, if the person let it fix something. The prompt is then
    /// the one that they confirmed, most of which Nook wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fix: Vec<Fault>,
}
