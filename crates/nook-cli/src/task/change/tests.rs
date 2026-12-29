use std::time::UNIX_EPOCH;

use nook_core::dependency::Holder;
use nook_core::event::{Conflicting, StartConflict};
use nook_core::queue::Turn;

use super::*;

fn id(id: u64) -> TaskId {
    TaskId::new(id).expect("the ID is valid")
}

/// Task 3, which has not started.
fn report(state: TaskState, reason: String) -> TaskReport {
    TaskReport {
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
        from_file: None,
        by_hand: None,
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
fn a_changed_task_says_that_a_rule_may_drop_it_or_that_this_was_refused() {
    let closed = "its pull request was closed, and";
    let held = format!("{closed} a rule may drop the task");
    let refused = format!("{closed} Nook could not drop the task, so you decide");
    let says = |state, why: &str| {
        now(&TaskReport {
            held_back_by: vec![Holder {
                task: id(2),
                state: TaskState::Running,
            }],
            ..report(state, format!("waiting because {why}"))
        })
    };

    assert_eq!(says(TaskState::Queued, "x"), "is queued");
    assert_eq!(
        says(TaskState::Queued, &held),
        format!("waits because {held}")
    );
    let both = format!("the only slot is in use; {held}");
    assert_eq!(
        says(TaskState::Queued, &both),
        format!("waits because {both}")
    );
    // The path of a disk.
    let path = format!("a\u{1b}[2J is almost full; {held}");
    assert_eq!(
        says(TaskState::Queued, &path),
        format!(r"waits because a\u{{1b}}[2J is almost full; {held}")
    );
    let waits = "waits for task 2 (running)";
    assert_eq!(says(TaskState::Waiting, "x"), waits);
    assert_eq!(says(TaskState::Waiting, &held), format!("{waits}; {held}"));
    for state in [TaskState::Queued, TaskState::Waiting] {
        assert_eq!(says(state, &refused), format!("waits because {refused}"));
    }
    assert_eq!(says(TaskState::Preparing, "x"), "started");
}
