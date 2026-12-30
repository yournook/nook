use super::Sign::{self, Asks, Bad, Broken, Good, Open, Runs, Without};
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::retry::auto::samples::will_be_retried;
use crate::task::samples::task;
use crate::task::{BeforeResume, Task, TaskState};

fn signs(task: &Task) -> (Sign, [Sign; 3]) {
    let progress = task.progress();
    let parts = [progress.agent, progress.gates, progress.person];
    (progress.task, parts)
}

/// A task in `state` that was in `before`, whose gates passed.
fn after(state: TaskState, before: TaskState) -> Task {
    Task {
        previous_state: Some(before),
        checks_passed: Some(true),
        ..task(state)
    }
}

#[test]
fn a_task_is_as_far_as_its_states_say() {
    use TaskState::{
        Cleaned, Dropped, Error, Failed, Merged, NeedsReview, Passed, Preparing, Queued, Running,
        Verifying, Waiting,
    };
    for (state, before, whole, parts) in [
        (Waiting, Waiting, Open, [Open, Open, Open]),
        (Queued, Waiting, Open, [Open, Open, Open]),
        (Preparing, Queued, Runs, [Runs, Open, Open]),
        (Running, Preparing, Runs, [Runs, Open, Open]),
        (Verifying, Running, Runs, [Good, Runs, Open]),
        (NeedsReview, Verifying, Asks, [Good, Good, Asks]),
        (Passed, Verifying, Good, [Good, Good, Without]),
        (Passed, NeedsReview, Good, [Good, Good, Good]),
        (Merged, NeedsReview, Good, [Good, Good, Good]),
        (Failed, Verifying, Bad, [Good, Bad, Asks]),
        // A person rejected it.
        (Failed, NeedsReview, Bad, [Good, Good, Bad]),
        (Error, Verifying, Broken, [Good, Broken, Asks]),
        (Error, Running, Broken, [Broken, Open, Asks]),
        (Cleaned, Passed, Without, [Open, Open, Open]),
        (Dropped, Failed, Without, [Open, Open, Open]),
    ] {
        let task = after(state, before);
        assert_eq!(signs(&task), (whole, parts), "{before} to {state}");
    }
}

#[test]
fn what_a_person_approved_can_have_failed_its_gates_or_had_none() {
    for (checks_passed, gates) in [(None, Without), (Some(false), Bad), (Some(true), Good)] {
        let task = Task {
            checks_passed,
            ..after(TaskState::Passed, TaskState::NeedsReview)
        };
        assert_eq!(signs(&task), (Good, [Good, gates, Good]));
    }
}

#[test]
fn a_task_whose_conversation_is_gone_is_as_far_as_before_the_resume() {
    use TaskState::{Dropped, Error, Passed, Verifying};
    for (state, previous, parts) in [
        (Passed, Verifying, [Good, Good, Asks]),
        (Error, Verifying, [Good, Broken, Asks]),
        (Dropped, Passed, [Open, Open, Open]),
    ] {
        let task = Task {
            before_resume: Some(Box::new(BeforeResume {
                state,
                reason: "why".to_owned(),
                previous_state: Some(previous),
            })),
            ..after(TaskState::Failed, TaskState::Running)
        };
        assert_eq!(signs(&task), (Bad, parts), "{state}");
    }
}

#[test]
fn only_what_needs_a_person_asks() {
    assert_eq!(signs(&will_be_retried()), (Bad, [Good, Bad, Open]));
    // Its pull request has problems.
    let passed = Task {
        commit: Some(sample_pull_request().commit),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(sample_status()),
        ..after(TaskState::Passed, TaskState::Verifying)
    };
    assert_eq!(signs(&passed), (Asks, [Good, Good, Without]));
}
