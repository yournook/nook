//! What a person can do to a task.
//!
//! Which action a state allows is not decided here. Each action names its rows of
//! the transition table, and the table says in which states they are. Opening a pull
//! request, merging it, closing it, and changing when a task starts are not in the table, so
//! `nook-core` is asked whether there is something to push, to merge, to close, or to change. The
//! same is true for the text of a task that no agent works on yet.

use std::sync::LazyLock;

use nook_core::ui_settings::{KeyAction, Keys};
use nook_protocol::task::{Task, TaskState};
use nook_protocol::transition::{Trigger, transitions};

use crate::card::has_other_commits;
use crate::parts::Button;
use crate::prompt_form;
use crate::theme::Hue;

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

    /// What it does to a task, as the transition table calls it.
    fn triggers(self) -> &'static [Trigger] {
        match self {
            Self::Approve => &[Trigger::Approve],
            Self::Reject => &[Trigger::Reject],
            Self::Stop => &[Trigger::Interrupted],
            Self::Fix => &[Trigger::Fix],
            Self::Resume => &[Trigger::Resume],
            Self::Retry => &[Trigger::Retry],
            Self::Update => &[Trigger::Update],
            Self::Recheck => &[Trigger::Recheck],
            Self::Change
            | Self::Prompt
            | Self::NoResume
            | Self::PullRequest
            | Self::Merge
            | Self::Close => &[],
            Self::Drop => &[Trigger::Drop],
        }
    }

    /// Whether the transition table has this action for `state`.
    pub(crate) fn is_allowed_in(self, state: TaskState) -> bool {
        allows(state, self.triggers())
    }

    /// Whether the task allows it. One that the user rejected is not checked again,
    /// because the gates do not judge what the user decided.
    pub(crate) fn is_possible(self, overview: &Task) -> bool {
        match self {
            Self::Change => overview.state.is_pending(),
            Self::Prompt => overview.prompt_edit().is_some(),
            Self::NoResume => overview.can_decline_resume(),
            Self::PullRequest => overview.commit_to_push().is_ok(),
            Self::Merge => overview.pull_request_to_merge().is_ok(),
            Self::Close => overview.pull_request_to_close().is_ok(),
            Self::Fix => overview.can_be_fixed(),
            // What the task is was said about other commits.
            Self::Recheck if overview.by_hand.is_some() => true,
            // The table allows it for those.
            Self::Recheck if overview.verdict_state() == TaskState::Passed => false,
            Self::Recheck | Self::Update if overview.rejection().is_some() => false,
            // The table knows the state now, and not the one before a conversation could not
            // go on.
            Self::Recheck | Self::Update if !self.is_allowed_in(overview.verdict_state()) => false,
            Self::Update if !overview.may_need_update() => false,
            _ => self.is_allowed_in(overview.state),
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

    /// Whether the core names it among [what helps](nook_protocol::cause::ActionKind), so that it
    /// has a reason if it does not.
    pub(crate) fn is_known_to_the_core(self) -> bool {
        !matches!(
            self,
            Self::Stop | Self::Prompt | Self::NoResume | Self::Merge | Self::Close
        )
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
            Self::NoResume => "no resume",
            Self::PullRequest => "pull request",
            Self::Close => "close PR",
            _ => self.name(),
        };
        Button::of(keys, self.key(), name)
    }

    /// Whether the task has an open pull request that cannot be merged now.
    pub(crate) fn merge_waits(overview: &Task) -> bool {
        Self::Close.is_possible(overview) && !Self::Merge.is_possible(overview)
    }

    /// The button for a [merge that waits](Self::merge_waits). Its key says why. The small one has
    /// to fit beside the others in 80 columns.
    pub(crate) fn waiting_merge(overview: &Task, is_small: bool, keys: &Keys) -> Option<Button> {
        let name = if is_small {
            "no merge"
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

/// Whether the transition table has a row for `state` and one of `triggers`.
pub(crate) fn allows(state: TaskState, triggers: &[Trigger]) -> bool {
    /// Read once: it never changes, and every drawing asks it for each action.
    static ROWS: LazyLock<Vec<(Option<TaskState>, Trigger)>> = LazyLock::new(|| {
        transitions()
            .map(|(from, trigger, _)| (from, trigger))
            .collect()
    });
    let mut rows = ROWS.iter();
    rows.any(|(from, trigger)| *from == Some(state) && triggers.contains(trigger))
}

#[cfg(test)]
mod tests;
