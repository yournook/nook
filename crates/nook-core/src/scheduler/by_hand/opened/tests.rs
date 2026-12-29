//! The tests with a pull request are in `follow/tests/by_hand.rs`.

use std::time::Duration;

use tokio::time::Instant;

use super::{Asked, is_as_before};
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn github_is_asked_less_and_less_often_until_another_commit_passes() {
    let mut asked = Asked::default();
    let key = |id| ("app".parse().unwrap(), TaskId::new(id).unwrap());
    let mut now = Instant::now();
    assert!(asked.is_due(key(1), "c1", now));
    for minutes in [1, 2, 4, 8, 16, 32, 60, 60] {
        let just_before = now + MINUTE * minutes - Duration::from_secs(1);
        assert!(!asked.is_due(key(1), "c1", just_before), "{minutes}");
        now += MINUTE * minutes;
        assert!(asked.is_due(key(1), "c1", now), "{minutes}");
    }
    assert!(asked.is_due(key(2), "c1", now), "another task");
    assert!(asked.is_due(key(1), "c2", now), "another commit");
    assert!(!asked.is_due(key(1), "c2", now));
    assert!(asked.is_due(key(1), "c2", now + MINUTE));
}

#[test]
fn a_pull_request_is_not_recorded_if_something_happened_to_the_task_while_github_was_asked() {
    let before = task(TaskState::Passed);
    assert!(is_as_before(&before.clone(), &before));
    let another_verdict = Task {
        state_event: before.state_event + 1,
        ..before.clone()
    };
    let another_pull_request = Task {
        pull_request: Some(sample_pull_request()),
        ..before.clone()
    };
    let another_status = Task {
        pull_request_status: Some(sample_status()),
        ..before.clone()
    };
    for now in [another_verdict, another_pull_request, another_status] {
        assert!(!is_as_before(&now, &before), "{now:?}");
    }
}
