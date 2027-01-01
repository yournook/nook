//! These tests protect `docs/task-model.md#which-task-is-next`.

use std::time::UNIX_EPOCH;

use super::Priority::Normal;
use super::{Turn, arrange};
use crate::event::TaskCreated;
use crate::task::{Task, TaskId, TaskState, samples};

#[test]
fn a_task_from_before_the_priorities_is_normal() {
    let created = crate::event::samples::created("nook/1");
    let stored = serde_json::to_value(&created).unwrap();
    assert_eq!(stored.get("priority"), None);
    let read: TaskCreated = serde_json::from_value(stored).unwrap();
    assert_eq!(read.priority, Normal);
}

#[test]
fn only_a_queued_task_without_a_conversation_names_those_with_its_files() {
    let task = |id, state, talks| Task {
        id: TaskId::new(id).unwrap(),
        talks,
        scope: vec!["src/**".parse().unwrap()],
        turn: Some(Box::new(Turn::new(UNIX_EPOCH))),
        ..samples::task(state)
    };
    let mut tasks = [
        task(1, TaskState::Running, false),
        task(2, TaskState::Queued, false),
        task(3, TaskState::Queued, true),
        task(4, TaskState::Waiting, false),
    ]
    .map(|task| (task.id, task))
    .into();
    arrange(&mut tasks);
    let named: Vec<_> = tasks.values().map(|task| task.same_files().len()).collect();
    assert_eq!(named, [0, 1, 0, 0]);
}
