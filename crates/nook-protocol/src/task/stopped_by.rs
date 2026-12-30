//! What stopped a task that is in Error, so that Nook can say what helps without reading that out of
//! the words of an error.

use serde::{Deserialize, Serialize};

use crate::transition::Trigger;

/// What stopped a task before its checks could say something about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum StoppedBy {
    /// Its worktree could not be made, or its setup failed.
    Preparation,
    /// Its agent could not start, or it failed, or Nook did after it and before the commit.
    Agent,
    /// Its agent ran longer than it may.
    AgentTimeout,
    /// A person stopped it.
    Person,
    /// The daemon ended while it ran.
    Daemon,
    /// A shared setting of Git changed while it ran.
    GitSettings,
    /// Its changes could not be committed.
    Commit,
    /// A gate could not run or ended without a result, or what they found could not be used.
    Gate,
}

impl StoppedBy {
    /// What `trigger` says about it. `None` if it stops no task.
    pub(crate) fn of(trigger: Trigger) -> Option<Self> {
        match trigger {
            Trigger::PreparationFailed => Some(Self::Preparation),
            Trigger::AgentFailed => Some(Self::Agent),
            Trigger::AgentTimedOut => Some(Self::AgentTimeout),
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
