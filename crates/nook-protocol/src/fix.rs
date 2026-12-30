//! What can be fixed after one confirmation of the user, and what Nook does then.

use std::fmt::{self};

use serde::{Deserialize, Serialize};

use crate::requests::asked_now;

/// Something that is wrong with a task and that its agent can fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fault {
    /// A gate that fails the task did not pass.
    GateNotPassed {
        /// The name of the gate.
        name: String,
    },
    /// Newer changes of the tasks that this one needs conflict with its own.
    EarlierConflict {
        /// The earlier tasks, such as `task 1 and task 2`.
        tasks: String,
    },
    /// The base branch conflicts with the commit of the task, as Nook found before the gates.
    BaseConflict {
        /// The base branch.
        base: String,
    },
    /// The pull request conflicts with its base branch.
    Conflict {
        /// The base branch.
        base: String,
    },
    /// The review of the pull request requests changes.
    ChangesRequested {
        /// The people who request them.
        by: Vec<String>,
    },
    /// A check of the pull request failed.
    CheckFailed {
        /// The name of the check.
        name: String,
    },
    /// The pull request was closed without a merge.
    Closed,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GateNotPassed { name } => write!(f, "gate did not pass: {name}"),
            Self::EarlierConflict { tasks } => {
                write!(f, "conflict with the last changes of {tasks}")
            }
            Self::BaseConflict { base } | Self::Conflict { base } => {
                write!(f, "conflict with {base}")
            }
            Self::ChangesRequested { by } => write!(f, "changes requested by {}", by.join(", ")),
            Self::CheckFailed { name } => write!(f, "CI failed: {name}"),
            Self::Closed => f.write_str("the pull request was closed without a merge"),
        }
    }
}

/// A fault with what the user sees about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultReport {
    /// What is wrong.
    #[serde(flatten)]
    pub fault: Fault,
    /// A few lines about it, such as those of the log that report a failure. They can be
    /// from anyone who can write to the pull request.
    pub details: Vec<String>,
}

/// What a fix of a task would do. The user confirms it. The answer to
/// [`Request::PlanFix`](crate::protocol::Request::PlanFix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixPlan {
    /// What is wrong. One fix is for all of it.
    pub faults: Vec<FaultReport>,
    /// The pull request that something is wrong with, if it is not only a gate.
    pub pull_request: Option<u64>,
    /// What the agent is told, which the user can change.
    pub prompt: String,
    /// How many comments the agent does not get, because their authors do not belong
    /// to the repository.
    pub ignored_comments: usize,
    /// The last event of the task that the plan knew. [`Request::FixTask`] needs it: what the
    /// user wrote for the task after it is added to the text, and nothing that was in the plan is.
    ///
    /// [`Request::FixTask`]: crate::protocol::Request::FixTask
    #[serde(default)]
    pub as_of: u64,
}

impl FixPlan {
    /// What is wrong, without the lines about it.
    #[must_use]
    pub fn faults(&self) -> Vec<Fault> {
        let faults = self.faults.iter();
        faults.map(|report| report.fault.clone()).collect()
    }

    /// What the agent is told if the user adds `added` and changes nothing else.
    #[must_use]
    pub fn prompt_with(&self, added: &str) -> String {
        self.prompt.clone() + &asked_now(added)
    }
}

#[cfg(test)]
mod tests;
