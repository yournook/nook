use strum::VariantArray as _;

use super::ActionKind;
use crate::task::samples::task;
use crate::task::{BeforeResume, Task, TaskState};

fn allowed(task: &Task) -> Vec<ActionKind> {
    use ActionKind::{CorrectOther, CorrectSettings, OnGitHub, Wait};
    let all = ActionKind::VARIANTS.iter().copied();
    all.filter(|kind| !matches!(kind, CorrectOther | CorrectSettings | Wait | OnGitHub))
        .filter(|&kind| task.allows(kind))
        .collect()
}

fn lost(state: TaskState, previous: TaskState) -> Task {
    Task {
        before_resume: Some(Box::new(BeforeResume {
            state,
            reason: "why".to_owned(),
            previous_state: Some(previous),
        })),
        ..task(TaskState::Failed)
    }
}

#[test]
fn a_terminal_needs_a_worktree_or_is_open_already() {
    let why = |task: &Task| task.why_no_terminal();
    let yet = "Task 18 has no worktree yet. Open the terminal once its agent has started.";
    let gone = "Task 18 is closed, so it has no worktree anymore.";
    for (state, says) in [
        (TaskState::Queued, Some(yet)),
        (TaskState::Running, None),
        (TaskState::NeedsReview, None),
        (TaskState::Failed, None),
        (TaskState::Merged, Some(gone)),
        (TaskState::Dropped, Some(gone)),
    ] {
        let told = why(&task(state));
        let told = told.map(|it| it.replace(&task(state).id.to_string(), "18"));
        assert_eq!(told.as_deref(), says, "{state}");
        let open = Task {
            has_terminal: true,
            ..task(state)
        };
        assert_eq!(why(&open), None, "{state}");
    }
    let again = Task {
        runs: 2,
        ..task(TaskState::Queued)
    };
    assert_eq!(why(&again), None, "the worktree of the run before stays");
    let after_setup = Task {
        previous_state: Some(TaskState::Preparing),
        ..task(TaskState::Error)
    };
    let says = "a person can look there why the setup failed";
    assert_eq!(why(&after_setup), None, "{says}");
}

#[test]
fn each_state_allows_what_makes_sense_in_it() {
    use ActionKind::{Approve, Change, Clean, Drop, Fix, MoreTime, Recheck, Reject, Resume, Retry};
    for &state in TaskState::VARIANTS {
        let expected: &[_] = match state {
            TaskState::Waiting | TaskState::Queued => &[Change, Drop],
            TaskState::Preparing
            | TaskState::Running
            | TaskState::Verifying
            | TaskState::Cleaned
            | TaskState::Merged => &[],
            TaskState::NeedsReview => &[Approve, Reject, Resume, Recheck, MoreTime, Clean, Drop],
            // This one has no commit to push.
            TaskState::Passed => &[Resume, Clean, Drop],
            TaskState::Failed => &[Fix, Resume, Retry, Recheck, MoreTime, Clean, Drop],
            TaskState::Error => &[Resume, Retry, Recheck, MoreTime, Clean, Drop],
            TaskState::Dropped => &[Resume, Retry],
        };
        assert_eq!(allowed(&task(state)), expected, "{state}");
    }
}

#[test]
fn a_rejected_task_can_run_again_but_is_not_checked_again() {
    let rejected = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..task(TaskState::Failed)
    };
    for rejected in [rejected, lost(TaskState::Failed, TaskState::NeedsReview)] {
        assert!(!rejected.allows(ActionKind::Recheck));
        assert!(!rejected.allows(ActionKind::Fix));
        assert!(rejected.allows(ActionKind::Retry));
    }
}

#[test]
fn a_task_whose_conversation_is_gone_is_checked_again_only_if_it_could_be_before() {
    use TaskState::{Dropped, Error, NeedsReview, Passed, Running, Verifying};
    for (state, previous, can) in [
        (NeedsReview, Verifying, true),
        (Error, Running, true),
        (Passed, Verifying, false),
        (Dropped, Passed, false),
    ] {
        let is_allowed = lost(state, previous).allows(ActionKind::Recheck);
        assert_eq!(is_allowed, can, "{state}");
    }
}

#[test]
fn a_conversation_can_start_once_there_was_a_worktree() {
    for &state in TaskState::VARIANTS {
        let can_start = state.is_finished() && !state.is_closed();
        assert_eq!(task(state).can_start_talk(), can_start, "{state}");
    }
    let never_ready = Task {
        previous_state: Some(TaskState::Preparing),
        ..task(TaskState::Error)
    };
    assert!(!never_ready.can_start_talk());
}
