//! What `nook status` says about the order in which tasks start, and about those that do not
//! start without the user.

use std::fmt::Write as _;
use std::time::SystemTime;

use nook_client::text::{age, one_line};
use nook_core::dependency::{self, Blocker, Holder};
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

/// What the user can do about a task that waits for one that was dropped or cleaned, for an
/// issue that is not planned, or for changes that conflict.
fn ways_out(task: &TaskReport) -> Option<String> {
    let id = task.id;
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
mod tests {
    use std::time::UNIX_EPOCH;

    use nook_core::dependency::{Blocker, BlockerStatus, Holder};
    use nook_core::issue::known::IssueRef;
    use nook_core::queue::Priority::{self, Low, Normal, Urgent};
    use nook_core::queue::{TakenOver, Turn};
    use nook_core::status::TaskReport;
    use nook_core::task::{TaskId, TaskState};

    use super::{facts, waits_for_tasks, ways_out};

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
                blocked_by: Vec::new(),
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
                starts: Box::default(),
                from_file: None,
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

    #[test]
    fn a_task_says_how_to_end_the_wait_for_what_nobody_does() {
        let id = |id| TaskId::new(id).expect("the ID is valid");
        let dropped = |task| Holder {
            task: id(task),
            state: TaskState::Dropped,
        };
        let blocker = |number, status| Blocker {
            issue: IssueRef {
                repository: None,
                number,
            },
            status,
        };
        let waiting = |on: &[u64], blocked_by| TaskReport {
            id: id(9),
            branch: "nook/9".to_owned(),
            state: TaskState::Waiting,
            reason: "its issue is blocked".to_owned(),
            waiting_check: None,
            held_back_by: on.iter().copied().map(dropped).collect(),
            blocked_by,
            about_earlier: None,
            priority: Normal,
            turn: Some(Box::new(Turn {
                since: UNIX_EPOCH,
                place: None,
                taken_over: None,
                stuck_behind: on.iter().copied().map(dropped).collect(),
                conflict: None,
                same_files: Vec::new(),
            })),
            activity: None,
            starts: Box::default(),
            from_file: None,
        };
        let task = waiting(
            &[1, 2],
            vec![
                blocker(4, BlockerStatus::Task { task: id(2) }),
                blocker(5, BlockerStatus::NotPlanned),
                blocker(6, BlockerStatus::Open),
            ],
        );
        assert_eq!(
            waits_for_tasks(&task).as_deref(),
            Some(
                "waits for task 1 (dropped), task 2 (dropped, #4 on GitHub), \
                 #5 (closed as not planned), #6 (open) · needs you"
            )
        );
        assert_eq!(
            ways_out(&task).as_deref(),
            Some(
                "run `nook task change 9 --not-after 1` and \
                 remove #4 from what blocks the issue on GitHub and \
                 remove #5 from what blocks the issue on GitHub, \
                 or give it up with `nook task drop 9`; \
                 for all that are stuck, run `nook task behind 1` and `nook task behind 2`"
            )
        );

        // No task was given up, so nothing is behind one.
        let task = waiting(&[], vec![blocker(5, BlockerStatus::NotPlanned)]);
        assert_eq!(
            ways_out(&task).as_deref(),
            Some(
                "remove #5 from what blocks the issue on GitHub, \
                 or give it up with `nook task drop 9`"
            )
        );

        // Somebody will close it.
        let task = waiting(&[], vec![blocker(6, BlockerStatus::Open)]);
        assert_eq!(
            waits_for_tasks(&task).as_deref(),
            Some("waits for #6 (open)")
        );
        assert_eq!(ways_out(&task), None);
    }
}
