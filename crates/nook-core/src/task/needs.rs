//! Whether a task needs a person, and why. The board and the issue of the task both follow
//! this, so that they never say different things.

use super::{Task, TaskState};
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
    /// Something is wrong with its pull request.
    PullRequest(Problem<'a>),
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
        needs.extend(problems.into_iter().map(Need::PullRequest));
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
            (self.update_conflict.is_some(), Need::UpdateConflict),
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
mod tests {
    use strum::VariantArray as _;

    use super::{Task, TaskState};
    use crate::earlier::event::samples::sample_conflict;
    use crate::event::{PushFailed, StartFailed};
    use crate::next_start::StartReason;
    use crate::pull_request::event::samples::sample_push_failed;
    use crate::retry::auto::samples::will_be_retried;
    use crate::task::samples::task;

    #[test]
    fn only_some_states_need_a_person_whatever_else_is_known() {
        for &state in TaskState::VARIANTS {
            let expected = matches!(
                state,
                TaskState::NeedsReview | TaskState::Failed | TaskState::Error
            );
            assert_eq!(task(state).needs_person(), expected, "{state}");
        }
    }

    #[test]
    fn a_failed_task_needs_a_person_only_if_nook_does_not_retry_it() {
        let retried = will_be_retried();
        assert!(!retried.needs_person());
        let not_started = Task {
            start_failed: Some(StartFailed {
                why: StartReason::AutoRetry,
                detail: "the worktree is gone".to_owned(),
            }),
            ..retried
        };
        assert!(not_started.needs_person());
    }

    #[test]
    fn a_passed_task_needs_a_person_when_it_needs_an_update() {
        let failed = |in_update| {
            Some(PushFailed {
                in_update,
                ..sample_push_failed()
            })
        };
        for push_failed in [None, failed(false), failed(true)] {
            for update_conflict in [None, Some(Box::new(sample_conflict()))] {
                let passed = Task {
                    push_failed: push_failed.clone(),
                    update_conflict,
                    ..task(TaskState::Passed)
                };
                assert_eq!(passed.needs_person(), passed.needs_update(), "{passed:?}");
            }
        }
    }
}
