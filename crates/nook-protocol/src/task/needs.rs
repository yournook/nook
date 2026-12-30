//! Whether a task needs a person, and why. The board and the issue of the task both follow
//! this, so that they never say different things.

use super::{Task, TaskState};
use crate::Error;
use crate::error::describe;
use crate::protocol::TaskNotClosed;
use crate::pull_request::Problem;

/// Why a task does not go on without a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need<'a> {
    /// A task that it waits for was dropped or cleaned.
    StuckBehind,
    /// The changes that it is to start with conflict.
    StartConflict,
    /// An issue that blocks its own was closed as not planned.
    NotPlanned,
    /// Its agent waits for the user in a conversation.
    Answer,
    /// It needs review.
    Review,
    /// A person rejected it.
    Rejected,
    /// The conversation could not go on: it was gone, or a variable stood in the way.
    ConversationGone,
    /// A check failed.
    CheckFailed,
    /// Its agent stopped at a limit of its plan.
    LimitReached,
    /// Something other than a check went wrong.
    Error,
    /// An earlier task that it is built on has other changes now.
    EarlierChanged,
    /// Those changes conflict with its own.
    UpdateConflict,
    /// Nook could not bring in what an earlier task became with its merge.
    UpdateFailed,
    /// Its pull request was merged and Nook could not close it, because of this. It tries again.
    NotClosed(&'a str),
    /// Something is wrong with its pull request.
    PullRequest(Problem<'a>),
}

/// That Nook could not close a task whose pull request was merged. It tries again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotClosed {
    /// Only the first try after the merge failed. That can pass by itself, so nobody has to know.
    MayPass,
    /// It failed again, because of this.
    Fails(String),
    /// It failed again, because of this, which is about what was merged and not about the task: Nook
    /// cannot tell whether that is all of the task, or it is more. That keeps nobody from dropping it.
    ByMerge(String),
}

impl NotClosed {
    /// What is in the way, if a person has to know.
    #[must_use]
    pub fn why(&self) -> Option<&str> {
        match self {
            Self::MayPass => None,
            Self::Fails(why) | Self::ByMerge(why) => Some(why),
        }
    }
}

impl From<&Error> for NotClosed {
    /// What is told of `error` from the second try on.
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
    /// Whether the task does not go on without a person.
    #[must_use]
    pub fn needs_person(&self) -> bool {
        !self.needs_from_person().is_empty()
    }

    /// Why the task does not go on without a person. Empty if it does, also if Nook is to start it
    /// again by itself, or if it is closed.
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

    fn needs_to_start(&self) -> Vec<Need<'_>> {
        of([
            (!self.stuck_behind().is_empty(), Need::StuckBehind),
            (self.open_conflict().is_some(), Need::StartConflict),
            (self.waits_for_not_planned(), Need::NotPlanned),
        ])
    }

    /// Together, these are [`Task::needs_update`].
    fn needs_for_update(&self) -> Vec<Need<'_>> {
        let failed = self.push_failed.as_ref();
        of([
            (
                self.changed_earlier().next().is_some(),
                Need::EarlierChanged,
            ),
            (self.conflicts_with_earlier(), Need::UpdateConflict),
            (
                failed.is_some_and(|failed| failed.in_update),
                Need::UpdateFailed,
            ),
        ])
    }
}

/// Those of `needs` that there are.
fn of<const N: usize>(needs: [(bool, Need<'_>); N]) -> Vec<Need<'_>> {
    { needs.into_iter() }
        .filter_map(|(is_so, need)| is_so.then_some(need))
        .collect()
}

/// `issue/report.rs` tests each reason, because the issue names it.
#[cfg(test)]
mod tests;
