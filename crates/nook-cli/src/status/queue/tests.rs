use std::time::UNIX_EPOCH;

use nook_core::dependency::{Blocker, BlockerStatus, Holder};
use nook_core::issue::known::IssueRef;
use nook_core::next_start::StartReport;
use nook_core::queue::Priority::{self, Low, Normal, Urgent};
use nook_core::queue::{Next, TakenOver, Turn};
use nook_core::retry_stop::RetryStop;
use nook_core::status::TaskReport;
use nook_core::task::{TaskId, TaskState};

use super::{facts, order, waits_for_tasks, ways_out};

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
            by_hand: None,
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

/// The reason is the one that the daemon gives, which looks at the rules.
#[test]
fn a_task_whose_pull_request_was_closed_says_so_wherever_it_says_when_it_starts() {
    let id = |id| TaskId::new(id).expect("the ID is valid");
    let report = |number, state, reason: &str, place| TaskReport {
        id: id(number),
        branch: format!("nook/{number}"),
        state,
        reason: format!("waiting because its pull request was closed, and {reason}"),
        waiting_check: None,
        held_back_by: if state == TaskState::Waiting {
            vec![Holder {
                task: id(2),
                state: TaskState::Running,
            }]
        } else {
            Vec::new()
        },
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Normal,
        turn: Some(Box::new(Turn {
            since: UNIX_EPOCH,
            place,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: Vec::new(),
        })),
        activity: None,
        starts: Box::default(),
        from_file: None,
        by_hand: None,
    };
    let (rule, person) = (
        "a rule may drop the task",
        "Nook could not drop the task, so you decide",
    );
    let queue = |task: &TaskReport| facts(task, UNIX_EPOCH)[1].1.clone().unwrap_or_default();

    // It keeps its place, and is not the next one, because others go first.
    let queued = report(3, TaskState::Queued, rule, Some(1));
    let next = report(4, TaskState::Queued, "x", Some(2));
    let next_reason = Next {
        task: next.id,
        reason: "the only slot is in use".to_owned(),
    };
    let waiting = report(5, TaskState::Waiting, rule, Some(3));
    let refused = report(6, TaskState::Queued, person, None);
    let tasks = [refused.clone(), waiting.clone(), next, queued.clone()];
    let rows = order(&tasks, Some(&next_reason), UNIX_EPOCH);
    let rows: Vec<_> = rows.trim().lines().map(str::trim).collect();
    let held = "its pull request was closed, and a rule may drop the task";
    assert!(rows[0].contains("start in this order"), "{rows:?}");
    for (row, number, why) in [
        (1, 3, held),
        (2, 4, "the only slot is in use"),
        (3, 5, held),
    ] {
        assert!(rows[row].contains(&format!("task {number}")), "{rows:?}");
        assert!(rows[row].ends_with(&format!(" · {why}")), "{rows:?}");
    }
    assert_eq!(rows.len(), 4, "{rows:?}");
    // The path of a disk cannot change what the terminal shows.
    let mut on_a_disk = queued.clone();
    on_a_disk.reason = format!("waiting because a\u{1b}[2J is almost full; {held}");
    let rows = order(&[on_a_disk], None, UNIX_EPOCH);
    assert!(rows.contains(r" · a\u{1b}[2J is almost full; "), "{rows:?}");
    assert_eq!(
        queue(&queued),
        format!("number 1 to start, waited 0s, {held}")
    );
    assert_eq!(waits_for_tasks(&queued), None);
    let waits = format!("waits for task 2 (running); {held}");
    assert_eq!(waits_for_tasks(&waiting), Some(waits));
    for task in [&queued, &waiting] {
        assert_eq!(ways_out(task), None);
    }

    for state in [TaskState::Queued, TaskState::Waiting] {
        let refused = report(6, state, person, None);
        assert_eq!(waits_for_tasks(&refused), None);
        assert_eq!(
            ways_out(&refused).as_deref(),
            Some("give it up with `nook task drop 6`, or reopen its pull request on GitHub")
        );
        let says = queue(&refused);
        assert!(says.starts_with("no place in the order"), "{says}");
        assert!(says.ends_with(person), "{says}");
    }
}

#[test]
fn a_retry_that_is_held_back_says_so_wherever_it_says_when_it_starts() {
    let id = |id| TaskId::new(id).expect("the ID is valid");
    let report = |retry_stop, same_files: &[u64]| TaskReport {
        id: id(3),
        branch: "nook/3".to_owned(),
        state: TaskState::Queued,
        reason: "waiting".to_owned(),
        waiting_check: None,
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Normal,
        turn: Some(Box::new(Turn {
            since: UNIX_EPOCH,
            place: Some(1),
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: same_files.iter().copied().map(id).collect(),
        })),
        activity: None,
        starts: Box::new(StartReport {
            retry_stop,
            ..StartReport::default()
        }),
        from_file: None,
        by_hand: None,
    };
    let stop = Some(RetryStop {
        task: id(2),
        at: UNIX_EPOCH,
    });
    let held = "the automatic retries of the project are stopped";
    let closed = "its pull request was closed, and a rule may drop the task";
    // It waits also for the files after a person allowed the retries, so those come first.
    for task in [report(stop, &[]), report(stop, &[2])] {
        let rows = order(std::slice::from_ref(&task), None, UNIX_EPOCH);
        assert!(rows.trim_end().ends_with(&format!(" · {held}")), "{rows}");
        let [_, (_, queue), _] = facts(&task, UNIX_EPOCH);
        let says = format!("number 1 to start, waited 0s, {held}");
        assert_eq!(queue, Some(says));
    }
    // The reason of the daemon says both.
    let mut both = report(stop, &[]);
    both.reason = format!("waiting because {held}; {closed}");
    let rows = order(&[both], None, UNIX_EPOCH);
    assert!(
        rows.trim_end().ends_with(&format!(" · {held}; {closed}")),
        "{rows}"
    );
    let free = order(&[report(None, &[])], None, UNIX_EPOCH);
    assert!(free.trim_end().ends_with("waited 0s"), "{free}");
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
        by_hand: None,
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
