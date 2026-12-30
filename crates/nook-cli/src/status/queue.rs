//! What `nook status` says about the order in which tasks start, and about those that do not
//! start without the user.

use std::fmt::Write as _;
use std::time::SystemTime;

use nook_client::text::{age, one_line};
use nook_core::records::queue::{Next, Priority};
use nook_core::records::status::TaskReport;
use nook_core::records::task::TaskState;
use nook_protocol::dependency::{self, Blocker, Holder};
use nook_protocol::event::StartConflict;

use super::section;

/// The tasks in the order in which they start, each with its priority and how long it has
/// waited, and why the next one has not started yet. So does each one that a task with the same files
/// holds back. It is empty if none is to start.
pub(super) fn order(tasks: &[TaskReport], next: Option<&Next>, now: SystemTime) -> String {
    let mut rows: Vec<_> = { tasks.iter() }
        .filter_map(|task| {
            let turn = task.turn.as_ref()?;
            let place = turn.place?;
            let mut waited = format!("waited {}", age(turn.since, now));
            let next = next.filter(|next| next.task == task.id);
            let why = next.map(|next| one_line(&next.reason));
            if let Some(why) = why.or_else(|| held_by(task)) {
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

/// What keeps this one from starting when it is its turn, so that others start before it.
fn held_by(task: &TaskReport) -> Option<String> {
    Some(task.turn.as_ref()?.same_files_hold()?.to_string())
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
/// of them. A task that [is left](TaskReport::is_left_in_the_queue) says it in its reason.
pub(super) fn waits_for_tasks(task: &TaskReport) -> Option<String> {
    if task.is_left_in_the_queue() {
        return None;
    }
    if let Some(conflict) = open_conflict(task) {
        return Some(format!("{conflict} · needs you"));
    }
    if task.state != TaskState::Waiting {
        return None;
    }
    let stuck_behind = stuck_behind(task);
    let is_not_planned = task.blocked_by.iter().any(Blocker::is_not_planned);
    let needs_you = if stuck_behind.is_empty() && !is_not_planned {
        ""
    } else {
        " · needs you"
    };
    let waits = dependency::describe_stuck(&task.held_back_by, &task.blocked_by, stuck_behind);
    Some(waits + needs_you)
}

fn stuck_behind(task: &TaskReport) -> &[Holder] {
    task.turn.as_ref().map_or(&[], |turn| &turn.stuck_behind)
}

fn open_conflict(task: &TaskReport) -> Option<&StartConflict> {
    task.turn.as_ref()?.open_conflict(&task.held_back_by)
}

/// The rows of the details about when the task starts.
pub(super) fn facts(task: &TaskReport, now: SystemTime) -> [(&'static str, Option<String>); 2] {
    let turn = task.turn.as_ref();
    let has_priority =
        task.priority != Priority::Normal || turn.is_some_and(|turn| turn.taken_over.is_some());
    let queue = turn.map(|turn| {
        let place = { turn.place }.map_or_else(
            || "no place in the order yet".to_owned(),
            |place| format!("number {place} to start"),
        );
        let hold = held_by(task).map_or_else(String::new, |hold| format!(", {hold}"));
        format!("{place}, waited {}{hold}", age(turn.since, now))
    });
    [
        ("priority", has_priority.then(|| priority(task))),
        ("queue", queue),
    ]
}

#[cfg(test)]
mod tests;
