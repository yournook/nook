//! What a card says about a task.

use std::time::UNIX_EPOCH;

use nook_app_model::card::{Now, TimeZone, reason};
use nook_app_model::nook_protocol::task::{BeforeResume, TaskState, samples};

/// The words of the person are about the work from before, and not about why the task waits now.
#[test]
fn a_rejected_task_whose_conversation_is_lost_says_what_has_happened_since() {
    let mut task = samples::task(TaskState::Failed);
    "the limit has to stay".clone_into(&mut task.reason);
    task.previous_state = Some(TaskState::NeedsReview);
    let now = Now {
        at: UNIX_EPOCH,
        zone: &TimeZone::UTC,
    };
    assert_eq!(reason(&task, now, true), "the limit has to stay");

    task.before_resume = Some(Box::new(BeforeResume {
        state: TaskState::Failed,
        reason: task.reason.clone(),
        previous_state: task.previous_state,
    }));
    task.previous_state = Some(TaskState::Running);
    "The conversation is gone".clone_into(&mut task.reason);
    assert_eq!(reason(&task, now, true), "The conversation is gone");
}
