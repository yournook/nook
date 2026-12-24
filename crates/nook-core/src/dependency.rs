//! What a task needs: the tasks that have to be done before it starts.
//!
//! Only the IDs are recorded, with the creation of the task and when the user changes them.
//! What holds a task back comes from the states of the others whenever somebody asks, so it
//! is never out of date.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::task::{TaskId, TaskState};

/// A task that is not done, so that one that needs it does not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// The task that is not done.
    pub task: TaskId,
    /// The state that it is in.
    pub state: TaskState,
}

impl Holder {
    /// Whether the user gave the task up. Nothing that Nook does by itself makes it pass
    /// anymore.
    pub(crate) fn was_given_up(&self) -> bool {
        matches!(self.state, TaskState::Cleaned | TaskState::Dropped)
    }
}

impl fmt::Display for Holder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.as_str().replace('_', " ");
        // Every other state can still lead to Passed.
        let never = if self.state == TaskState::Cleaned {
            ", so it never passes"
        } else {
            ""
        };
        write!(f, "task {} ({state}{never})", self.task)
    }
}

/// Those of the tasks in `after` that are not done, in the same order. A task without a
/// state is one that cannot be read, so it counts as one that went wrong.
pub fn holders(
    after: &[TaskId],
    state_of: impl Fn(TaskId) -> Option<TaskState>,
) -> impl Iterator<Item = Holder> {
    after
        .iter()
        .map(move |&task| Holder {
            task,
            state: state_of(task).unwrap_or(TaskState::Error),
        })
        .filter(|holder| !holder.state.is_done())
}

/// Says what a task waits for, such as `waits for task 12 (failed), task 13 (running)`.
#[must_use]
pub fn describe(holders: &[Holder]) -> String {
    let holders: Vec<String> = holders.iter().map(ToString::to_string).collect();
    format!("waits for {}", holders.join(", "))
}

/// Says the same, and which tasks in `stuck_behind` the user gave up that only others wait
/// for: `waits for task 2 (waiting), stuck behind task 1 (dropped)`.
#[must_use]
pub fn describe_stuck(holders: &[Holder], stuck_behind: &[Holder]) -> String {
    let others = { stuck_behind.iter() }.filter(|holder| !holders.contains(holder));
    let others: Vec<String> = others.map(ToString::to_string).collect();
    let text = describe(holders);
    if others.is_empty() {
        return text;
    }
    format!("{text}, stuck behind {}", others.join(", "))
}

/// Says which tasks would wait for each other if `id` needed the tasks in `after`, or `None`
/// if there would be no circle. `after_of` gives what another task needs.
pub fn describe_circle<'a>(
    id: TaskId,
    after: &'a [TaskId],
    after_of: impl Fn(TaskId) -> &'a [TaskId],
) -> Option<String> {
    let circle = circle(id, after, after_of)?;
    let tasks = circle.iter().chain([&id]).map(|id| format!("task {id}"));
    let tasks: Vec<_> = tasks.collect();
    Some(format!(
        "the tasks would wait for each other in a circle: {}",
        tasks.join(" needs ")
    ))
}

/// The tasks of the circle that there would be if `id` needed the tasks in `after`, from
/// `id` on, each one before one that it needs. `after_of` gives what another task needs.
fn circle<'a>(
    id: TaskId,
    after: &'a [TaskId],
    after_of: impl Fn(TaskId) -> &'a [TaskId],
) -> Option<Vec<TaskId>> {
    let mut seen = BTreeSet::new();
    let mut paths: Vec<Vec<TaskId>> = after.iter().map(|&task| vec![id, task]).collect();
    while let Some(mut path) = paths.pop() {
        let last = *path.last().expect("a path has a task");
        if last == id {
            path.pop();
            return Some(path);
        }
        if seen.insert(last) {
            let longer = |&next| [path.as_slice(), &[next]].concat();
            paths.extend(after_of(last).iter().map(longer));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Holder, circle, describe, describe_stuck, holders};
    use crate::task::{TaskId, TaskState};
    use strum::VariantArray as _;

    fn ids<const N: usize>(ids: [u64; N]) -> Vec<TaskId> {
        ids.map(|id| TaskId::new(id).unwrap()).to_vec()
    }

    #[test]
    fn a_task_is_held_back_by_all_that_neither_passed_nor_was_merged() {
        for &state in TaskState::VARIANTS {
            let is_held = holders(&ids([1]), |_| Some(state)).count() == 1;
            let is_done = matches!(state, TaskState::Passed | TaskState::Merged);
            assert_eq!(is_held, !is_done, "{state}");
        }
    }

    #[test]
    fn what_holds_a_task_back_is_named_with_its_state() {
        let states = |id: TaskId| match id.get() {
            1 => Some(TaskState::Passed),
            2 => Some(TaskState::NeedsReview),
            3 => Some(TaskState::Cleaned),
            _ => None,
        };
        let holders: Vec<_> = holders(&ids([1, 2, 3, 4]), states).collect();
        assert_eq!(
            describe(&holders),
            "waits for task 2 (needs review), task 3 (cleaned, so it never passes), task 4 (error)"
        );
    }

    #[test]
    fn a_task_that_was_given_up_is_named_once() {
        let holder = |id, state| Holder {
            task: TaskId::new(id).unwrap(),
            state,
        };
        let dropped = holder(1, TaskState::Dropped);
        let waiting = holder(2, TaskState::Waiting);
        assert_eq!(
            describe_stuck(&[dropped], &[dropped]),
            "waits for task 1 (dropped)"
        );
        assert_eq!(
            describe_stuck(&[waiting], &[dropped]),
            "waits for task 2 (waiting), stuck behind task 1 (dropped)"
        );
    }

    #[test]
    fn a_circle_is_found_with_the_tasks_in_it() {
        // 2 needs 1, 3 needs 2, 4 needs 1 and 3, and 5 needs nothing.
        let needs = [ids([]), ids([1]), ids([2]), ids([1, 3]), ids([])];
        let found = |id, after: &[TaskId]| {
            let after_of = |task: TaskId| {
                let at = usize::try_from(task.get()).unwrap() - 1;
                needs.get(at).map_or(&[][..], Vec::as_slice)
            };
            circle(TaskId::new(id).unwrap(), after, after_of)
        };
        assert_eq!(found(6, &ids([6])), Some(ids([6])));
        assert_eq!(found(6, &ids([1, 3, 4, 5])), None);
        assert_eq!(found(1, &ids([5, 3])), Some(ids([1, 3, 2])));
        assert_eq!(found(5, &ids([4])), None);
    }
}
