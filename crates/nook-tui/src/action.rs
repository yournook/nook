//! What a person can do to a task.
//!
//! Which action a task allows is not decided here: [`Task`] says it for every client.

use nook_protocol::cause::ActionKind;
use nook_protocol::task::Task;

use crate::card::has_other_commits;
use crate::parts::Button;
use crate::prompt_form;
use crate::text::sentence;
use crate::theme::Hue;
use crate::ui_settings::{KeyAction, Keys};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Approve,
    Reject,
    Stop,
    /// Change the priority of a task that has not started, and what it waits for.
    Change,
    /// Let the agent fix what is wrong with the task or its pull request.
    Fix,
    /// Let the agent go on in its last conversation, or retry if it cannot.
    Resume,
    /// Run the agent again in a new conversation.
    Retry,
    /// Change what a task is asked that has not started, or add to what its next automatic retry
    /// is told.
    Prompt,
    /// Keep Nook from resuming it by itself once a usage limit is over.
    NoResume,
    /// Bring in what the tasks that it needs have now, and run the gates again.
    Update,
    Recheck,
    /// Push the branch and open a pull request, or push to the one that is open.
    PullRequest,
    /// Merge the pull request on GitHub.
    Merge,
    /// Close the pull request on GitHub without a merge.
    Close,
    Drop,
}

impl Action {
    /// In the order in which they are offered.
    pub(crate) const ALL: [Self; 15] = [
        Self::Approve,
        Self::Reject,
        Self::Stop,
        Self::Change,
        Self::Fix,
        Self::Resume,
        Self::Retry,
        Self::Prompt,
        Self::NoResume,
        Self::Update,
        Self::Recheck,
        Self::PullRequest,
        Self::Merge,
        Self::Close,
        Self::Drop,
    ];

    /// What the core calls it. `None` for what the task offers whether or not the core says that it
    /// [helps](nook_protocol::cause).
    pub(crate) fn kind(self) -> Option<ActionKind> {
        Some(match self {
            Self::Approve => ActionKind::Approve,
            Self::Reject => ActionKind::Reject,
            Self::Change => ActionKind::Change,
            Self::Fix => ActionKind::Fix,
            Self::Resume => ActionKind::Resume,
            Self::Retry => ActionKind::Retry,
            Self::Update => ActionKind::Update,
            Self::Recheck => ActionKind::Recheck,
            Self::PullRequest => ActionKind::OpenPullRequest,
            Self::Drop => ActionKind::Drop,
            Self::Stop | Self::Prompt | Self::NoResume | Self::Merge | Self::Close => return None,
        })
    }

    /// Whether the task allows it.
    pub(crate) fn is_possible(self, overview: &Task) -> bool {
        match self {
            Self::Stop => overview.state.is_active(),
            Self::Prompt => overview.prompt_edit().is_some(),
            Self::NoResume => overview.can_decline_resume(),
            Self::Merge => overview.pull_request_to_merge().is_ok(),
            Self::Close => overview.pull_request_to_close().is_ok(),
            _ => self.kind().is_some_and(|kind| overview.allows(kind)),
        }
    }

    /// The actions that are shown for a task.
    pub(crate) fn offered(overview: &Task) -> Vec<Self> {
        let mut all = Self::ALL.to_vec();
        all.retain(|action| action.is_possible(overview));
        if Self::Resume.is_beside_a_decision(overview) {
            // In 80 columns the last ones have no room, and what decides about the result needs it.
            all.retain(|action| *action != Self::Resume);
            all.push(Self::Resume);
        }
        all
    }

    /// Whether this is a resume of a task that has a result to decide about, such as one that
    /// passed. It is one of the things that are done less often then.
    pub(crate) fn is_beside_a_decision(self, overview: &Task) -> bool {
        self == Self::Resume && self.is_possible(overview) && !Self::Retry.is_possible(overview)
    }

    /// Whether it is done less often for the task, so that it has only a small button.
    pub(crate) fn is_small(self, overview: &Task) -> bool {
        matches!(
            self,
            Self::Change | Self::Prompt | Self::NoResume | Self::Recheck | Self::Close | Self::Drop
        ) || self.is_beside_a_decision(overview)
    }

    /// What `key` does to the task `overview`, or would do if the task allowed it. What stops a
    /// task that works also stops the plan to resume one.
    pub(crate) fn of_key(key: KeyAction, overview: Option<&Task>) -> Option<Self> {
        let action = Self::ALL.into_iter().find(|action| action.key() == key)?;
        if action == Self::Stop && overview.is_some_and(|it| Self::NoResume.is_possible(it)) {
            return Some(Self::NoResume);
        }
        Some(action)
    }

    /// What has its key.
    pub(crate) fn key(self) -> KeyAction {
        match self {
            Self::Approve => KeyAction::Approve,
            Self::Reject => KeyAction::Reject,
            // No task has both.
            Self::Stop | Self::NoResume => KeyAction::Stop,
            Self::Change => KeyAction::Change,
            Self::Fix => KeyAction::Fix,
            Self::Resume => KeyAction::Resume,
            Self::Retry => KeyAction::Retry,
            Self::Prompt => KeyAction::Prompt,
            Self::Update => KeyAction::Update,
            Self::Recheck => KeyAction::Recheck,
            Self::PullRequest => KeyAction::PullRequest,
            Self::Merge => KeyAction::Merge,
            Self::Close => KeyAction::ClosePullRequest,
            Self::Drop => KeyAction::Drop,
        }
    }

    /// One word for it, which is also its command after `:`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Stop => "stop",
            Self::Change => "change",
            Self::Fix => "fix",
            Self::Resume => "resume",
            Self::Retry => "retry",
            Self::Prompt => "prompt",
            Self::NoResume => "no-resume",
            Self::Update => "update",
            Self::Recheck => "recheck",
            Self::PullRequest => "pr",
            Self::Merge => "merge",
            // Closing alone could mean the details.
            Self::Close => "close-pr",
            Self::Drop => "drop",
        }
    }

    /// A small button for it, for the task `overview`.
    pub(crate) fn button(self, overview: &Task, keys: &Keys) -> Button {
        let name = match self {
            Self::Prompt => prompt_form::verb(overview.prompt_edit()),
            Self::NoResume => "No resume",
            Self::PullRequest => "Pull request",
            Self::Close => "Close PR",
            _ => self.name(),
        };
        Button::of(keys, self.key(), sentence(name))
    }

    /// Whether the task has an open pull request that cannot be merged now.
    pub(crate) fn merge_waits(overview: &Task) -> bool {
        Self::Close.is_possible(overview) && !Self::Merge.is_possible(overview)
    }

    /// The button for a [merge that waits](Self::merge_waits). Its key says why. The small one has
    /// to fit beside the others in 80 columns.
    pub(crate) fn waiting_merge(overview: &Task, is_small: bool, keys: &Keys) -> Option<Button> {
        let name = if is_small {
            "No merge"
        } else if has_other_commits(overview) {
            // Nook does not merge them later either.
            "Merge, not here"
        } else {
            "Merge, not yet"
        };
        Self::merge_waits(overview).then(|| Button::of(keys, KeyAction::Merge, name).dimmed())
    }

    /// What is said of a task that it cannot be, or of its pull request that it was not.
    pub(crate) fn done(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
            Self::Stop => "stopped",
            Self::Change => "changed",
            Self::Fix => "fixed",
            Self::Resume => "resumed",
            Self::Retry => "run again",
            Self::Prompt => "given your text",
            Self::NoResume => "kept from resuming",
            Self::Update => "updated",
            Self::Recheck => "checked again",
            Self::PullRequest => "put into a pull request",
            Self::Merge => "merged",
            Self::Close => "closed",
            Self::Drop => "dropped",
        }
    }

    /// The color of its dialog and of its large button.
    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Approve | Self::PullRequest | Self::Merge => Hue::Green,
            Self::Reject | Self::Stop | Self::NoResume | Self::Close | Self::Drop => Hue::Red,
            Self::Change
            | Self::Fix
            | Self::Resume
            | Self::Retry
            | Self::Prompt
            | Self::Update
            | Self::Recheck => Hue::Blue,
        }
    }
}

#[cfg(test)]
mod tests;
