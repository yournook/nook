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
