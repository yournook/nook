//! Which action a task allows is not decided here: [`Task`] says it for every client.

use nook_protocol::cause::ActionKind;
use nook_protocol::pull_request::HoldChange;
use nook_protocol::task::Task;
use nook_words::say;

use crate::card::has_other_commits;
use crate::parts::Button;
use crate::prompt_form;
use crate::theme::Hue;
use nook_client::ui_settings::{KeyAction, Keys};
use nook_protocol::task::{TaskId, TaskState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Approve,
    Reject,
    Stop,
    Change,
    Fix,
    Resume,
    Retry,
    /// Before the start, or for the next automatic retry.
    Prompt,
    /// No automatic resume once a usage limit is over.
    NoResume,
    Update,
    Recheck,
    PullRequest,
    Merge,
    /// Nook does not merge it by itself then.
    HoldMerge,
    LetNookMerge,
    Close,
    Drop,
}

impl Action {
    /// In the order in which they are offered.
    pub(crate) const ALL: [Self; 17] = [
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
        Self::HoldMerge,
        Self::LetNookMerge,
        Self::Close,
        Self::Drop,
    ];

    /// `None` for what the task offers whether or not the core says that it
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
            Self::Stop
            | Self::Prompt
            | Self::NoResume
            | Self::Merge
            | Self::HoldMerge
            | Self::LetNookMerge
            | Self::Close => return None,
        })
    }

    pub(crate) fn is_possible(self, overview: &Task) -> bool {
        match self {
            Self::Stop => overview.state.is_active(),
            Self::Prompt => overview.prompt_edit().is_some(),
            Self::NoResume => overview.can_decline_resume(),
            Self::Merge => overview.pull_request_to_merge().is_ok(),
            Self::HoldMerge => overview.can_change_hold(HoldChange::Hold),
            Self::LetNookMerge => overview.can_change_hold(HoldChange::Release),
            Self::Close => overview.pull_request_to_close().is_ok(),
            _ => self.kind().is_some_and(|kind| overview.allows(kind)),
        }
    }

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

    /// Whether this is a resume of a task that has a result to decide about.
    pub(crate) fn is_beside_a_decision(self, overview: &Task) -> bool {
        self == Self::Resume && self.is_possible(overview) && !Self::Retry.is_possible(overview)
    }

    pub(crate) fn is_small(self, overview: &Task) -> bool {
        matches!(
            self,
            Self::Change
                | Self::Prompt
                | Self::NoResume
                | Self::Recheck
                | Self::HoldMerge
                | Self::LetNookMerge
                | Self::Close
                | Self::Drop
        ) || self.is_beside_a_decision(overview)
    }

    /// Whether the task goes on without the person then. What only changes the task, or keeps nook
    /// from going on with it, does not.
    pub(crate) fn ends_the_turn(self) -> bool {
        !matches!(
            self,
            Self::Change | Self::Prompt | Self::NoResume | Self::HoldMerge | Self::LetNookMerge
        )
    }

    /// Of two with the same key, no task allows both. The first one says why neither can be done.
    pub(crate) fn of_key(key: KeyAction, overview: Option<&Task>) -> Option<Self> {
        let mut all = Self::ALL.into_iter().filter(|action| action.key() == key);
        let first = all.next()?;
        let other = all.find(|other| overview.is_some_and(|it| other.is_possible(it)));
        Some(other.unwrap_or(first))
    }

    pub(crate) fn key(self) -> KeyAction {
        match self {
            Self::Approve => KeyAction::Approve,
            Self::Reject => KeyAction::Reject,
            // What stops a task that works also stops the plan to resume one.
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
            Self::HoldMerge | Self::LetNookMerge => KeyAction::HoldMerge,
            Self::Close => KeyAction::ClosePullRequest,
            Self::Drop => KeyAction::Drop,
        }
    }

    /// Also its command after `:`.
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
            Self::HoldMerge => "hold-merge",
            Self::LetNookMerge => "release-merge",
            // Closing alone could mean the details.
            Self::Close => "close-pr",
            Self::Drop => "drop",
        }
    }

    /// As short as on a small button.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Approve => say!("Approve"),
            Self::Reject => say!("Reject"),
            Self::Stop => say!("Stop"),
            Self::Change => say!("Change"),
            Self::Fix => say!("Fix"),
            Self::Resume => say!("Resume"),
            Self::Retry => say!("Retry"),
            Self::Prompt => say!("Edit"),
            Self::NoResume => say!("No resume"),
            Self::Update => say!("Update"),
            Self::Recheck => say!("Recheck"),
            Self::PullRequest => say!("Pull request"),
            Self::Merge => say!("Merge"),
            Self::HoldMerge => say!("Hold merge"),
            Self::LetNookMerge => say!("Let nook merge"),
            Self::Close => say!("Close PR"),
            Self::Drop => say!("Drop"),
        }
    }

    pub(crate) fn button(self, overview: &Task, keys: &Keys) -> Button {
        let name = match self {
            Self::Prompt => prompt_form::verb(overview.prompt_edit()),
            _ => self.label(),
        };
        Button::of(keys, self.key(), name)
    }

    pub(crate) fn merge_waits(overview: &Task) -> bool {
        Self::Close.is_possible(overview) && !Self::Merge.is_possible(overview)
    }

    /// Its key says why. The small one has to fit beside the others in 80 columns.
    pub(crate) fn waiting_merge(overview: &Task, is_small: bool, keys: &Keys) -> Option<Button> {
        let name = if is_small {
            say!("No merge")
        } else if has_other_commits(overview) {
            // Nook does not merge them later either.
            say!("Merge, not here")
        } else {
            say!("Merge, not yet")
        };
        Self::merge_waits(overview).then(|| Button::of(keys, KeyAction::Merge, name).dimmed())
    }

    /// Why its key refuses a task in this `state`.
    pub(crate) fn refused(self, id: TaskId, state: TaskState) -> String {
        let state = state.words();
        match self {
            Self::Approve => say!("Task {id} is {state}, so it cannot be approved.", id, state),
            Self::Reject => say!("Task {id} is {state}, so it cannot be rejected.", id, state),
            Self::Stop => say!("Task {id} is {state}, so it cannot be stopped.", id, state),
            Self::Change => say!("Task {id} is {state}, so it cannot be changed.", id, state),
            Self::Fix => say!("Task {id} is {state}, so it cannot be fixed.", id, state),
            Self::Resume => say!("Task {id} is {state}, so it cannot be resumed.", id, state),
            Self::Retry => say!(
                "Task {id} is {state}, so it cannot be run again.",
                id,
                state
            ),
            Self::Prompt => say!(
                "Task {id} is {state}, so it cannot be given your text.",
                id,
                state
            ),
            Self::NoResume => say!(
                "Task {id} is {state}, so it cannot be kept from resuming.",
                id,
                state
            ),
            Self::Update => say!("Task {id} is {state}, so it cannot be updated.", id, state),
            Self::Recheck => say!(
                "Task {id} is {state}, so it cannot be checked again.",
                id,
                state
            ),
            Self::PullRequest => say!(
                "Task {id} is {state}, so it cannot be put into a pull request.",
                id,
                state
            ),
            Self::Merge | Self::HoldMerge | Self::LetNookMerge => {
                say!("Task {id} is {state}, so it cannot be merged.", id, state)
            }
            Self::Close => say!("Task {id} is {state}, so it cannot be closed.", id, state),
            Self::Drop => say!("Task {id} is {state}, so it cannot be dropped.", id, state),
        }
    }

    /// The daemon or GitHub said why, and that comes after it.
    pub(crate) fn did_not_work(self, task: TaskId) -> String {
        match self {
            Self::Approve => say!("Task {task} was not approved", task),
            Self::Reject => say!("Task {task} was not rejected", task),
            Self::Stop => say!("Task {task} was not stopped", task),
            Self::Change => say!("Task {task} was not changed", task),
            Self::Fix => say!("Task {task} was not fixed", task),
            Self::Resume => say!("Task {task} was not resumed", task),
            Self::Retry => say!("Task {task} was not run again", task),
            Self::Prompt => say!("Task {task} was not given your text", task),
            Self::NoResume => say!("Task {task} was not kept from resuming", task),
            Self::Update => say!("Task {task} was not updated", task),
            Self::Recheck => say!("Task {task} was not checked again", task),
            Self::PullRequest => say!("Task {task} was not put into a pull request", task),
            Self::Merge => say!("The pull request of task {task} was not merged", task),
            Self::HoldMerge => say!("Task {task} was not held back from the merge", task),
            Self::LetNookMerge => say!("Task {task} was not given to nook to merge", task),
            Self::Close => say!("The pull request of task {task} was not closed", task),
            Self::Drop => say!("Task {task} was not dropped", task),
        }
    }

    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Approve | Self::PullRequest | Self::Merge | Self::LetNookMerge => Hue::Green,
            Self::Reject
            | Self::Stop
            | Self::NoResume
            | Self::HoldMerge
            | Self::Close
            | Self::Drop => Hue::Red,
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
