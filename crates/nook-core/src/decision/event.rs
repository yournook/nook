//! What is recorded about a decision of a person.

use serde::{Deserialize, Serialize};

/// A decision of a person about a task that needs review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// Who decided.
    pub by: Decider,
    /// The commit of the task that was decided about: the last one recorded,
    /// which the checks ran against.
    pub commit: String,
    /// What was decided, and why.
    #[serde(flatten)]
    pub verdict: Verdict,
}

/// Who made a [`Decision`], as opposed to a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    /// The person who runs nook.
    User,
}

/// What a person decided.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The task passes, with a reason if the person gave one.
    Approved { reason: Option<String> },
    /// The task fails, for a reason that was required.
    Rejected { reason: String },
}

#[cfg(test)]
mod tests;
