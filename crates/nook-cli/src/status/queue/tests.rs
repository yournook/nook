use std::time::UNIX_EPOCH;

use nook_core::records::issue::known::IssueRef;
use nook_core::records::queue::Priority::{self, Low, Normal, Urgent};
use nook_core::records::queue::{TakenOver, Turn};
use nook_core::records::status::TaskReport;
use nook_core::records::task::{TaskId, TaskState};
use nook_core::service::cause::{Cause, CauseKind, NeedsYou};
use nook_protocol::dependency::{Blocker, BlockerStatus, Holder};

use super::{facts, order, waits_for_tasks};

#[test]
fn the_details_name_a_priority_that_is_not_normal_or_was_taken_over() {
    let said = |priority: Priority, taken_over: Option<Priority>| {
        let id = |id| TaskId::new(id).expect("the ID is valid");
        let task = TaskReport {
            tokens: None,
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
            merge: Box::default(),
            by_hand: None,
            has_terminal: false,
            needs_you: None,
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
fn a_task_whose_pull_request_was_closed_has_no_place_and_leaves_the_rest_to_its_reason() {
    let id = |id| TaskId::new(id).expect("the ID is valid");
    for state in [TaskState::Queued, TaskState::Waiting] {
        let task = TaskReport {
            tokens: None,
            id: id(3),
            branch: "nook/3".to_owned(),
            state,
            reason: "waiting because its pull request was closed, so you decide".to_owned(),
            waiting_check: None,
            held_back_by: vec![Holder {
                task: id(2),
                state: TaskState::Running,
            }],
            blocked_by: Vec::new(),
            about_earlier: None,
            priority: Normal,
            turn: Some(Box::new(Turn {
                since: UNIX_EPOCH,
                place: None,
                taken_over: None,
                stuck_behind: Vec::new(),
                conflict: None,
                same_files: Vec::new(),
            })),
            activity: None,
            starts: Box::default(),
            merge: Box::default(),
            by_hand: None,
            has_terminal: false,
            needs_you: Some(Box::new(NeedsYou {
                causes: vec![Cause {
                    kind: CauseKind::PullRequestClosed,
                    text: String::new(),
                    detail: None,
                    over_at: None,
                    look_at: Vec::new(),
                }],
                actions: Vec::new(),
            })),
        };
        assert_eq!(waits_for_tasks(&task), None);
        assert_eq!(order(std::slice::from_ref(&task), None, UNIX_EPOCH), "");
        let [_, (_, queue)] = facts(&task, UNIX_EPOCH);
        assert_eq!(
            queue.as_deref(),
            Some("no place in the order yet, waited 0s")
        );
    }
}

#[test]
fn a_task_says_whether_it_waits_for_what_nobody_does() {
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
        tokens: None,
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
        merge: Box::default(),
        by_hand: None,
        has_terminal: false,
        needs_you: None,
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

    let task = waiting(&[], vec![blocker(5, BlockerStatus::NotPlanned)]);
    assert_eq!(
        waits_for_tasks(&task).as_deref(),
        Some("waits for #5 (closed as not planned) · needs you")
    );

    let task = waiting(&[], vec![blocker(6, BlockerStatus::Open)]);
    assert_eq!(
        waits_for_tasks(&task).as_deref(),
        Some("waits for #6 (open)")
    );
}
