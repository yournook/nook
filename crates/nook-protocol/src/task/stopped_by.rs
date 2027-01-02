//! What stopped a task that is in Error, so that Nook need not read that out of the words of an
//! error.

use serde::{Deserialize, Serialize};

use crate::transition::Trigger;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum StoppedBy {
    Preparation,
    /// Its agent could not start, or it failed, or Nook did after it and before the commit.
    Agent,
    /// Or it ended because its time was nearly over, and may not be done.
    AgentTimeout,
    Person,
    Daemon,
    GitSettings,
    Commit,
    /// A gate could not run or ended without a result, or what they found could not be used.
    Gate,
}

impl StoppedBy {
    pub(crate) fn of(trigger: Trigger) -> Option<Self> {
        match trigger {
            Trigger::PreparationFailed => Some(Self::Preparation),
            Trigger::AgentFailed => Some(Self::Agent),
            Trigger::AgentTimedOut | Trigger::WorkUnfinished => Some(Self::AgentTimeout),
            Trigger::Interrupted => Some(Self::Person),
            Trigger::DaemonCrashed => Some(Self::Daemon),
            Trigger::SettingsChanged => Some(Self::GitSettings),
            Trigger::CommitFailed => Some(Self::Commit),
            Trigger::CheckNotStarted => Some(Self::Gate),
            Trigger::Run
            | Trigger::RunAtLimit
            | Trigger::RunWaiting
            | Trigger::DependenciesMet
            | Trigger::DependencyOpen
            | Trigger::SlotFreed
            | Trigger::Cancel
            | Trigger::PreparationSucceeded
            | Trigger::ChangesConflict
            | Trigger::AgentSucceeded
            | Trigger::ChecksPassed
            | Trigger::SignalsFound
            | Trigger::CheckFailed
            | Trigger::Approve
            | Trigger::Reject
            | Trigger::Clean
            | Trigger::Drop
            | Trigger::Merge
            | Trigger::Recheck
            | Trigger::Retry
            | Trigger::RetryAtLimit
            | Trigger::Talk
            | Trigger::NothingChanged
            | Trigger::Fix
            | Trigger::FixAtLimit
            | Trigger::NothingFixed
            | Trigger::Update
            | Trigger::AutoRetry
            | Trigger::AutoRetryAtLimit
            | Trigger::Resume
            | Trigger::ResumeAtLimit
            | Trigger::ConditionMet
            | Trigger::ConditionMetAtLimit
            | Trigger::ResourcesLow
            | Trigger::ChecksRestarted
            | Trigger::ConversationGone
            | Trigger::ConflictToSolve
            | Trigger::SolvingFailed => None,
        }
    }
}

#[cfg(test)]
mod tests;
