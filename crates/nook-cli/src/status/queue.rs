//! What `nook status` says about the order in which tasks start, and about those that do not
//! start without the user.

use std::fmt::Write as _;
use std::time::SystemTime;

use nook_client::text::{age, one_line};
use nook_core::dependency::{self, Holder};
use nook_core::event::StartConflict;
use nook_core::queue::{Next, Priority};
use nook_core::status::TaskReport;
use nook_core::task::{TaskId, TaskState};

use super::section;

/// The tasks in the order in which they start, each with its priority and how long it has
/// waited, and why the next one has not started yet. So does each one that a task with the same
/// files holds back. It is empty if none is to start.
pub(super) fn order(tasks: &[TaskReport], next: Option<&Next>, now: SystemTime) -> String {
    let mut rows: Vec<_> = { tasks.iter() }
        .filter_map(|task| {
            let turn = task.turn.as_ref()?;
            let place = turn.place?;
            let mut waited = format!("waited {}", age(turn.since, now));
            let next = next.filter(|next| next.task == task.id);
            let why = next.map(|next| one_line(&next.reason));
            if let Some(why) = why.or_else(|| Some(turn.same_files_hold()?.to_string())) {
                let _ = write!(waited, " · {why}");
            }
            Some((place, [format!("task {}", task.id), priority(task), waited]))
        })
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    rows.sort_unstable_by_key(|&(place, _)| place);
    let rows: Vec<_> = rows.into_iter().map(|(_, row)| row).collect();
    section("start in this order", &rows)
}

/// The priority of the task, and the one that it took over: `low, urgent for task 5`.
fn priority(task: &TaskReport) -> String {
    let taken_over = task.turn.as_ref().and_then(|turn| turn.taken_over);
    taken_over.map_or_else(
        || task.priority.to_string(),
        |over| {
            format!(
                "{}, {} for task {}",
                task.priority, over.priority, over.from
            )
        },
    )
}

/// The tasks that this one waits for, or that conflict, and whether it needs the user because
/// of them.
pub(super) fn waits_for_tasks(task: &TaskReport) -> Option<String> {
    if let Some(conflict) = open_conflict(task) {
        return Some(format!("{conflict} · needs you"));
    }
    let stuck_behind = stuck_behind(task);
    let needs_you = if stuck_behind.is_empty() {
        ""
    } else {
        " · needs you"
    };
    (!task.held_back_by.is_empty())
        .then(|| dependency::describe_stuck(&task.held_back_by, stuck_behind) + needs_you)
}

fn stuck_behind(task: &TaskReport) -> &[Holder] {
    task.turn.as_ref().map_or(&[], |turn| &turn.stuck_behind)
}

fn open_conflict(task: &TaskReport) -> Option<&StartConflict> {
    task.turn.as_ref()?.open_conflict(&task.held_back_by)
}

/// The rows of the details about when the task starts.
pub(super) fn facts(task: &TaskReport, now: SystemTime) -> [(&'static str, Option<String>); 3] {
    let turn = task.turn.as_ref();
    let has_priority =
        task.priority != Priority::Normal || turn.is_some_and(|turn| turn.taken_over.is_some());
    let queue = turn.map(|turn| {
        let place = { turn.place }.map_or_else(
            || "no place in the order yet".to_owned(),
            |place| format!("number {place} to start"),
        );
        let hold = turn.same_files_hold();
        let hold = hold.map_or_else(String::new, |hold| format!(", {hold}"));
        format!("{place}, waited {}{hold}", age(turn.since, now))
    });
    [
        ("priority", has_priority.then(|| priority(task))),
        ("queue", queue),
        ("needs you", ways_out(task)),
    ]
}

/// What the user can do about a task that waits for one that was dropped or cleaned, or for
/// changes that conflict.
fn ways_out(task: &TaskReport) -> Option<String> {
    let id = task.id;
    if let Some(conflict) = open_conflict(task) {
        return Some(conflict.ways_out(id));
    }
    let stuck_behind = stuck_behind(task);
    if stuck_behind.is_empty() {
        return None;
    }
    let given_up: Vec<TaskId> = { stuck_behind.iter() }
        .filter(|holder| task.held_back_by.contains(holder))
        .map(|holder| holder.task)
        .collect();
    let free = if given_up.is_empty() {
        let between = { task.held_back_by.iter() }.filter(|it| it.state == TaskState::Waiting);
        let between: Vec<_> = between.map(|it| format!("task {}", it.task)).collect();
        format!("free {}", between.join(" and "))
    } else {
        let options = given_up.iter().map(|on| format!(" --not-after {on}"));
        format!("run `nook task change {id}{}`", options.collect::<String>())
    };
    Some(format!("{free}, or give it up with `nook task drop {id}`"))
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use nook_core::queue::Priority::{self, Low, Normal, Urgent};
    use nook_core::queue::{TakenOver, Turn};
    use nook_core::status::TaskReport;
    use nook_core::task::{TaskId, TaskState};

    use super::facts;

    #[test]
    fn the_details_name_a_priority_that_is_not_normal_or_was_taken_over() {
        let said = |priority: Priority, taken_over: Option<Priority>| {
            let id = |id| TaskId::new(id).expect("the ID is valid");
            let task = TaskReport {
                id: id(2),
                branch: "nook/2".to_owned(),
                state: TaskState::Queued,
                reason: "waiting for one of 1 slots".to_owned(),
                waiting_check: None,
                held_back_by: Vec::new(),
                about_earlier: None,
                priority,
                turn: Some(Box::new(Turn {
                    since: UNIX_EPOCH,
                    place: Some(1),
                    taken_over: taken_over.map(|priority| TakenOver {
                        priority,
                        from: id(5),
                    }),
                    stuck_behind: Vec::new(),
                    conflict: None,
                    same_files: Vec::new(),
                })),
                activity: None,
            };
            let [(name, said), ..] = facts(&task, UNIX_EPOCH);
            assert_eq!(name, "priority");
            said
        };
        assert_eq!(said(Normal, None), None);
        assert_eq!(said(Low, None).as_deref(), Some("low"));
        let taken_over = said(Normal, Some(Urgent));
        assert_eq!(taken_over.as_deref(), Some("normal, urgent for task 5"));
    }
}
