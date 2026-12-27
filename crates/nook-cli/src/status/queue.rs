//! What `nook status` says about the order in which tasks start, and about those that do not
//! start without the user.

use std::fmt::Write as _;
use std::time::SystemTime;

use nook_client::text::{age, one_line};
use nook_core::dependency::{self, Blocker, Holder};
use nook_core::event::StartConflict;
use nook_core::hold::{self, Hold};
use nook_core::pull_request::ClosedInQueue;
use nook_core::queue::{Next, Priority};
use nook_core::status::TaskReport;
use nook_core::task::{TaskId, TaskState};

use super::section;

/// The tasks in the order in which they start, each with its priority and how long it has
/// waited, and why the next one has not started yet. So does each one that its closed pull request,
/// the stop of the automatic retries, or a task with the same files holds back. It is empty if none
/// is to start.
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

/// What the closed pull request of `task` means for it, and what else it waits for, for the terminal:
/// that can name a disk by its path.
pub(crate) fn by_closing(task: &TaskReport) -> Option<(ClosedInQueue, String)> {
    let (closed, why) = hold::by_closing(&task.reason)?;
    Some((closed, one_line(why)))
}

/// What keeps this one from starting when it is its turn, so that others start before it.
fn held_by(task: &TaskReport) -> Option<String> {
    let closed = by_closing(task).map(|(_, why)| why);
    let retries = task.starts.retry_stop.map(|_| Hold::Retries.to_string());
    let held = closed.or(retries);
    held.or_else(|| Some(task.turn.as_ref()?.same_files_hold()?.to_string()))
}

/// Whether Nook could not drop the task by a rule, so that it never starts by itself.
fn is_refused(task: &TaskReport) -> bool {
    matches!(by_closing(task), Some((ClosedInQueue::Refused, _)))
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
/// of them. If its drop by a rule was refused, its reason says all.
pub(super) fn waits_for_tasks(task: &TaskReport) -> Option<String> {
    if is_refused(task) {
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
    let closed = by_closing(task).map_or_else(String::new, |(_, why)| format!("; {why}"));
    Some(waits + needs_you + &closed)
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
        let hold = held_by(task).map_or_else(String::new, |hold| format!(", {hold}"));
        format!("{place}, waited {}{hold}", age(turn.since, now))
    });
    [
        ("priority", has_priority.then(|| priority(task))),
        ("queue", queue),
        ("needs you", ways_out(task)),
    ]
}

/// What the user can do about a task that waits for one that was dropped or cleaned, for an
/// issue that is not planned, or for changes that conflict, or whose drop by a rule was refused.
fn ways_out(task: &TaskReport) -> Option<String> {
    let id = task.id;
    if is_refused(task) {
        return Some(format!(
            "give it up with `nook task drop {id}`, or reopen its pull request on GitHub"
        ));
    }
    if let Some(conflict) = open_conflict(task) {
        return Some(conflict.ways_out(id));
    }
    let stuck_behind = stuck_behind(task);
    let given_up: Vec<TaskId> = { stuck_behind.iter() }
        .filter(|holder| task.held_back_by.contains(holder))
        .map(|holder| holder.task)
        .collect();
    let mut free = Vec::new();
    if given_up.is_empty() && !stuck_behind.is_empty() {
        let between = { task.held_back_by.iter() }.filter(|it| it.state == TaskState::Waiting);
        let between: Vec<_> = between.map(|it| format!("task {}", it.task)).collect();
        free.push(format!("free {}", between.join(" and ")));
    }
    // Only GitHub ends what comes from there.
    let issue_of = |&on: &TaskId| dependency::issue_of(on, &task.blocked_by);
    let options: Vec<String> = { given_up.iter() }
        .filter(|on| issue_of(on).is_none())
        .map(|on| format!(" --not-after {on}"))
        .collect();
    if !options.is_empty() {
        let options = options.concat();
        free.push(format!("run `nook task change {id}{options}`"));
    }
    let not_planned = { task.blocked_by.iter() }
        .filter(|blocker| task.state == TaskState::Waiting && blocker.is_not_planned());
    let on_github: Vec<_> = { given_up.iter().filter_map(issue_of) }
        .chain(not_planned.map(|blocker| &blocker.issue))
        .map(|issue| format!("remove {issue} from what blocks the issue on GitHub"))
        .collect();
    free.extend(on_github);
    if free.is_empty() {
        return None;
    }
    let free = free.join(" and ");
    let this_one = format!("{free}, or give it up with `nook task drop {id}`");
    let all: Vec<_> = { stuck_behind.iter() }
        .map(|holder| format!("`nook task behind {}`", holder.task))
        .collect();
    if all.is_empty() {
        return Some(this_one);
    }
    let all = all.join(" and ");
    Some(format!("{this_one}; for all that are stuck, run {all}"))
}

#[cfg(test)]
mod tests;
