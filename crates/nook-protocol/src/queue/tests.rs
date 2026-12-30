//! The order in which the event store starts tasks, and what it says about it before.
//! They protect `docs/task-model.md#which-task-is-next`.

use super::Priority::Normal;
use crate::event::TaskCreated;

#[test]
fn a_task_from_before_the_priorities_is_normal() {
    let created = crate::event::samples::created("nook/1");
    let stored = serde_json::to_value(&created).unwrap();
    assert_eq!(stored.get("priority"), None);
    let read: TaskCreated = serde_json::from_value(stored).unwrap();
    assert_eq!(read.priority, Normal);
}
