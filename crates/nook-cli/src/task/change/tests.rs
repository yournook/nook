use std::time::UNIX_EPOCH;

use nook_core::event::{Conflicting, StartConflict};
use nook_core::queue::Turn;

use super::*;

#[test]
fn the_name_of_a_file_in_a_conflict_cannot_change_what_the_terminal_shows() {
    let id = |id| TaskId::new(id).expect("the ID is valid");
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
        id: id(3),
        branch: "nook/3".to_owned(),
        state: TaskState::Waiting,
        reason: String::new(),
        waiting_check: None,
        held_back_by: Vec::new(),
        blocked_by: Vec::new(),
        about_earlier: None,
        priority: Priority::Normal,
        turn: Some(Box::new(Turn {
            since: UNIX_EPOCH,
            place: None,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: Some(Box::new(conflict)),
            same_files: Vec::new(),
        })),
        activity: None,
        starts: Box::default(),
        from_file: None,
    };
    assert_eq!(
        now(&task),
        r"waits because the changes of task 1 and task 2 conflict in a\u{1b}[2J b"
    );
}
