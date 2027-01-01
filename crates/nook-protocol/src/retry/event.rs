use serde::{Deserialize, Serialize};

use crate::fix::Fault;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    /// Without what they asked for before, which the agent gets too. If they wrote nothing, what
    /// they wrote for the task, or for a conversation, what the last run was asked to do. `None` if
    /// that is nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    pub agent: String,
    /// Never if Nook lets a task that has ended run again by itself, as nobody may be there.
    pub interactive: bool,
    /// The prompt is then the one that the person confirmed, most of which Nook wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fix: Vec<Fault>,
}
