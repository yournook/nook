use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, TaskCreated};
use crate::fix::Fault;
use crate::limit_wait::LimitStep;

/// What the run of an agent was started for. It follows from the event that began the run.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Purpose {
    #[default]
    First,
    /// A person talks to the agent, also in the first run.
    Talk,
    /// A person asked for it.
    Retry,
    /// Also by a person. The agent goes on in its conversation.
    Resume,
    /// Nook did it by itself after a failure, as `[retry]` says.
    AutoRetry,
    /// Nook did it by itself once the limit of the plan was over.
    AfterLimit,
    /// Of a gate of nook.
    FixGate,
    /// Of a check on GitHub.
    FixCi,
    FixReview,
    /// Also if Nook asked for it before the gates.
    FixConflict,
    /// Of the reason for which the pull request was closed.
    FixClosed,
    /// Of more than one of these at once.
    FixSeveral,
}

impl Purpose {
    #[must_use]
    pub fn of_first(created: &TaskCreated) -> Self {
        if created.interactive {
            Self::Talk
        } else {
            Self::First
        }
    }

    /// Only for a change that [starts a run](StateChanged::starts_run) of an agent.
    #[must_use]
    pub fn of(change: &StateChanged) -> Self {
        let fix = change.retry.as_ref().map_or(&[][..], |retry| &retry.fix);
        // Nook asks for the same again when it goes on by itself, which costs tokens for another
        // reason.
        if change.auto_retry {
            Self::AutoRetry
        } else if change.limit_step == Some(LimitStep::Over) {
            Self::AfterLimit
        } else if change.asks_to_solve() {
            Self::FixConflict
        } else if change.interactive() == Some(true) {
            Self::Talk
        } else if let Some(purpose) = Self::of_fix(fix) {
            purpose
        } else if change.resumes {
            Self::Resume
        } else {
            Self::Retry
        }
    }

    fn of_fix(faults: &[Fault]) -> Option<Self> {
        let mut purposes = faults.iter().map(|fault| match fault {
            Fault::GateNotPassed { .. } => Self::FixGate,
            Fault::CheckFailed { .. } => Self::FixCi,
            Fault::ChangesRequested { .. } => Self::FixReview,
            Fault::Conflict { .. } | Fault::BaseConflict { .. } | Fault::EarlierConflict { .. } => {
                Self::FixConflict
            }
            Fault::Closed => Self::FixClosed,
        });
        let first = purposes.next()?;
        let is_one = purposes.all(|purpose| purpose == first);
        Some(if is_one { first } else { Self::FixSeveral })
    }

    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::First => say!("first run"),
            Self::Talk => say!("conversation with you"),
            Self::Retry => say!("retry", as "why a run was started"),
            Self::Resume => say!("resume", as "why a run was started"),
            Self::AutoRetry => say!("automatic retry"),
            Self::AfterLimit => say!("after the limit of the plan"),
            Self::FixGate => say!("fix of a gate"),
            Self::FixCi => say!("fix of CI"),
            Self::FixReview => say!("fix of a review"),
            Self::FixConflict => say!("fix of a conflict"),
            Self::FixClosed => say!("fix of a closed pull request"),
            Self::FixSeveral => say!("fix of several things"),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

#[cfg(test)]
mod tests;
