//! What can be fixed after one confirmation of the user, and what Nook does then.

use std::fmt::{self};

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::requests::asked_now;

/// Something that is wrong with a task and that its agent can fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fault {
    /// Only a gate that fails the task.
    GateNotPassed {
        name: String,
    },
    /// Newer changes of the tasks that this one needs conflict with its own.
    EarlierConflict {
        tasks: String,
    },
    /// Nook found this conflict before the gates.
    BaseConflict {
        base: String,
    },
    Conflict {
        base: String,
    },
    ChangesRequested {
        by: Vec<String>,
    },
    CheckFailed {
        name: String,
    },
    /// Without a merge.
    Closed,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GateNotPassed { name } => f.write_str(&say!("gate did not pass: {name}", name)),
            Self::EarlierConflict { tasks } => {
                f.write_str(&say!("conflict with the last changes of {tasks}", tasks))
            }
            Self::BaseConflict { base } | Self::Conflict { base } => {
                f.write_str(&say!("conflict with {base}", base))
            }
            Self::ChangesRequested { by } => f.write_str(&say!(
                "changes requested by {people}",
                people = by.join(", ")
            )),
            Self::CheckFailed { name } => f.write_str(&say!("CI failed: {names}", names = name)),
            Self::Closed => f.write_str(say!("the pull request was closed without a merge")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultReport {
    #[serde(flatten)]
    pub fault: Fault,
    /// These can be from anyone who can write to the pull request.
    pub details: Vec<String>,
}

/// The user confirms it. The answer to [`Request::PlanFix`](crate::protocol::Request::PlanFix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixPlan {
    pub faults: Vec<FaultReport>,
    /// This is `None` if only a gate is wrong.
    pub pull_request: Option<u64>,
    /// The user can change this.
    pub prompt: String,
    /// The authors of these comments do not belong to the repository.
    pub ignored_comments: usize,
    /// The last event that the plan knew. [`Request::FixTask`] needs it: what the user wrote for
    /// the task after it is added to the text, and nothing that was in the plan is.
    ///
    /// [`Request::FixTask`]: crate::protocol::Request::FixTask
    #[serde(default)]
    pub as_of: u64,
}

impl FixPlan {
    #[must_use]
    pub fn faults(&self) -> Vec<Fault> {
        let faults = self.faults.iter();
        faults.map(|report| report.fault.clone()).collect()
    }

    #[must_use]
    pub fn prompt_with(&self, added: &str) -> String {
        self.prompt.clone() + &asked_now(added)
    }
}

#[cfg(test)]
mod tests;
