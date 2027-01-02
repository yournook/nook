//! The board and the issue of a task both follow this, so that they never say different things.

use super::{Task, TaskState};
use crate::Error;
use crate::error::describe;
use crate::event::PushFailed;
use crate::protocol::TaskNotClosed;
use crate::pull_request::{Mergeability, Problem};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need<'a> {
    StuckBehind,
    StartConflict,
    /// An issue that blocks its own was closed as not planned.
    NotPlanned,
    /// Its agent waits for the user in a conversation.
    Answer,
    Review,
    Rejected,
    /// It was gone, or a variable stood in the way.
    ConversationGone,
    CheckFailed,
    LimitReached,
    Error,
    EarlierChanged,
    UpdateConflict,
    /// Nook could not bring in what an earlier task became with its merge.
    UpdateFailed,
    /// Nook could not bring the base branch in for the pull request.
    BaseFailed,
    /// Nook brought the base branch in again and again, and it moved before each merge.
    BaseMoves,
    /// Nook could not close it after the merge, because of this, and tries again.
    NotClosed(&'a str),
    PullRequest(Problem<'a>),
}

/// Nook could not close a task whose pull request was merged, and tries again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotClosed {
    /// Only the first try failed. That can pass by itself, so nobody has to know.
    MayPass,
    Fails(String),
    /// This is about what was merged and not about the task: Nook cannot tell whether that is all
    /// of the task, or it is more. That keeps nobody from dropping it.
    ByMerge(String),
}

impl NotClosed {
    #[must_use]
    pub fn why(&self) -> Option<&str> {
        match self {
            Self::MayPass => None,
            Self::Fails(why) | Self::ByMerge(why) => Some(why),
        }
    }
}

impl From<&Error> for NotClosed {
    /// From the second try on.
    fn from(error: &Error) -> Self {
        let is_by_merge = matches!(
            error,
            Error::MergeUnknown { .. } | Error::MergedWithMore { .. }
        );
        let kind = if is_by_merge {
            Self::ByMerge
        } else {
            Self::Fails
        };
        kind(describe(error))
    }
}

impl From<TaskNotClosed> for NotClosed {
    fn from(told: TaskNotClosed) -> Self {
        match told.why {
            None => Self::MayPass,
            Some(why) if told.by_merge => Self::ByMerge(why),
            Some(why) => Self::Fails(why),
        }
    }
}

impl Task {
    #[must_use]
    pub fn needs_person(&self) -> bool {
        !self.needs_from_person().is_empty()
    }

    /// Empty if the task goes on without a person, also if Nook is to start it again by itself, or
    /// if it is closed.
    #[must_use]
    pub fn needs_from_person(&self) -> Vec<Need<'_>> {
        if self.next_start().is_some() {
            return Vec::new();
        }
        let mut needs = match self.state {
            _ if self.is_left_in_the_queue() => Vec::new(),
            TaskState::Waiting => return self.needs_to_start(),
            TaskState::Running if self.waits_for_user() => return vec![Need::Answer],
            TaskState::Queued
            | TaskState::Preparing
            | TaskState::Running
            | TaskState::Verifying
            | TaskState::Cleaned
            | TaskState::Dropped
            | TaskState::Merged => return Vec::new(),
            TaskState::NeedsReview => vec![Need::Review],
            TaskState::Failed if self.rejection().is_some() => vec![Need::Rejected],
            TaskState::Failed if self.verdict_state() != TaskState::Failed => {
                vec![Need::ConversationGone]
            }
            TaskState::Failed => vec![Need::CheckFailed],
            TaskState::Error if self.stopped_at_limit.is_some_and(|stop| stop.is_last_end) => {
                vec![Need::LimitReached]
            }
            TaskState::Error => vec![Need::Error],
            TaskState::Passed => self.needs_for_update(),
        };
        let problems = self.pull_request_problems();
        needs.extend(problems.into_iter().map(|problem| {
            let why = self.not_closed.as_ref().and_then(NotClosed::why);
            match why.filter(|_| problem == Problem::Merged) {
                Some(why) => Need::NotClosed(why),
                None => Need::PullRequest(problem),
            }
        }));
        needs
    }

    fn has_github_conflict(&self) -> bool {
        { self.pull_request_status.as_ref() }
            .is_some_and(|status| matches!(status.mergeability, Mergeability::Conflict(_)))
    }

    fn needs_to_start(&self) -> Vec<Need<'_>> {
        of([
            (!self.stuck_behind().is_empty(), Need::StuckBehind),
            (self.open_conflict().is_some(), Need::StartConflict),
            (self.waits_for_not_planned(), Need::NotPlanned),
        ])
    }

    /// The first three are [`Task::needs_update`]. A conflict that GitHub sees too is one of the pull
    /// request.
    fn needs_for_update(&self) -> Vec<Need<'_>> {
        let failed = self.push_failed.as_ref();
        of([
            (
                self.changed_earlier().next().is_some(),
                Need::EarlierChanged,
            ),
            (self.conflicts_with_earlier(), Need::UpdateConflict),
            (
                failed.is_some_and(PushFailed::is_about_earlier),
                Need::UpdateFailed,
            ),
            (
                failed.is_some_and(|failed| failed.base.is_some()) && !self.has_github_conflict(),
                Need::BaseFailed,
            ),
            (self.is_outrun_by_base(), Need::BaseMoves),
        ])
    }
}

fn of<const N: usize>(needs: [(bool, Need<'_>); N]) -> Vec<Need<'_>> {
    { needs.into_iter() }
        .filter_map(|(is_so, need)| is_so.then_some(need))
        .collect()
}

/// `issue/report.rs` tests each reason, because the issue names it.
#[cfg(test)]
mod tests;
