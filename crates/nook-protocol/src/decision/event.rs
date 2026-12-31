//! What is recorded about a decision of a person.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub by: Decider,
    /// The commit of the task that was decided about: the last one recorded,
    /// which the checks ran against.
    pub commit: String,
    #[serde(flatten)]
    pub verdict: Verdict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    /// The person who runs nook.
    User,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The task passes, with a reason if the person gave one.
    Approved { reason: Option<String> },
    /// The task fails, for a reason that was required.
    Rejected { reason: String },
}
