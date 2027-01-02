use std::time::UNIX_EPOCH;

use nook_core::records::queue::Turn;
use nook_core::service::cause::{Cause, CauseKind, NeedsYou};
use nook_protocol::dependency::Holder;
use nook_protocol::event::{Conflicting, StartConflict};

use super::*;

fn id(id: u64) -> TaskId {
    TaskId::new(id).expect("the ID is valid")
}

fn report(state: TaskState, reason: String) -> TaskReport {
    TaskReport {
        tokens: None,
        id: id(3),
        branch: "nook/3".to_owned(),
        state,
        reason,
        waiting_check: None,
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Priority::Normal,
        turn: None,
        activity: None,
        starts: Box::default(),
        merge: Box::default(),
        by_hand: None,
        has_terminal: false,
        needs_you: None,
    }
}

#[test]
fn the_name_of_a_file_in_a_conflict_cannot_change_what_the_terminal_shows() {
    let conflicting = |task| Conflicting {
        task: id(task),
        state: TaskState::Passed,
        commit: None,
    };
    let conflict = StartConflict {
        tasks: vec![conflicting(1), conflicting(2)],
        files: vec!["a\u{1b}[2J\nb".to_owned()],
    };
    let task = TaskReport {
        turn: Some(Box::new(Turn {
            since: UNIX_EPOCH,
            place: None,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: Some(Box::new(conflict)),
            same_files: Vec::new(),
        })),
        ..report(TaskState::Waiting, String::new())
    };
    assert_eq!(
        now(&task),
        r"waits because the changes of task 1 and task 2 conflict in a\u{1b}[2J b"
    );
}

#[test]
fn a_changed_task_whose_pull_request_was_closed_says_that_a_person_decides() {
    let says = |state, is_closed: bool| {
        let causes = vec![Cause {
            kind: CauseKind::PullRequestClosed,
            text: String::new(),
            detail: None,
            over_at: None,
            look_at: Vec::new(),
        }];
        now(&TaskReport {
            held_back_by: vec![Holder {
                task: id(2),
                state: TaskState::Running,
            }],
            needs_you: is_closed.then(|| {
                Box::new(NeedsYou {
                    causes,
                    actions: Vec::new(),
                })
            }),
            ..report(state, "waiting".to_owned())
        })
    };

    assert_eq!(says(TaskState::Queued, false), "is queued");
    let waits = "waits for task 2 (running)";
    assert_eq!(says(TaskState::Waiting, false), waits);
    for state in [TaskState::Queued, TaskState::Waiting] {
        let decide = "waits because its pull request was closed, so you decide";
        assert_eq!(says(state, true), decide);
    }
    assert_eq!(says(TaskState::Preparing, false), "started");
}
