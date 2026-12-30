use std::time::UNIX_EPOCH;

use super::AFTER_LIMIT;
use crate::task::event::samples::sample_limit;
use crate::task::samples::task;
use crate::task::{LimitStop, Task, TaskState};

#[test]
fn a_retry_proposes_why_the_last_attempt_was_not_enough() {
    let failed = Task {
        prompt: Some("Fix it".to_owned()),
        reason: "Too slow".to_owned(),
        ..task(TaskState::Failed)
    };
    let rejected = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..failed.clone()
    };
    let at_limit = Task {
        stopped_at_limit: Some(LimitStop {
            limit: sample_limit(),
            account: None,
            at: UNIX_EPOCH,
            is_last_end: true,
        }),
        ..failed.clone()
    };
    let without_prompt = Task {
        prompt: None,
        ..at_limit.clone()
    };
    for (task, text) in [
        (failed, ""),
        (rejected, "The last attempt was rejected: Too slow"),
        (at_limit, AFTER_LIMIT),
        (without_prompt, ""),
    ] {
        assert_eq!(task.text_for_retry(), text);
    }
}
