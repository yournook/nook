use strum::VariantArray as _;

use super::{Task, TaskState};
use crate::earlier::event::samples::{sample_base_conflict, sample_conflict};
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
    // Only the first one is with an earlier task.
    let conflicts = [Some(sample_conflict()), Some(sample_base_conflict()), None];
    for push_failed in [None, failed(false), failed(true)] {
        for update_conflict in conflicts.clone() {
            let passed = Task {
                push_failed: push_failed.clone(),
                update_conflict: update_conflict.map(Box::new),
                ..task(TaskState::Passed)
            };
            assert_eq!(passed.needs_person(), passed.needs_update(), "{passed:?}");
        }
    }
}
