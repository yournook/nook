use nook_protocol::event::{CommitRecorded, TaskCreated};

use super::{Conflicting, StartConflict};
use crate::records::store::fixture::{Fixture, change, created, note};
use crate::records::task::TaskState;

#[test]
fn a_task_waits_with_its_conflict_until_a_task_in_it_has_another_commit() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let commit = |hash: &str| CommitRecorded {
        commit: hash.to_owned(),
        created: true,
    };
    let mut tasks = Vec::new();
    for (branch, hash) in [("nook/1", "c1"), ("nook/2", "c2")] {
        let passed = TaskCreated {
            state: TaskState::Passed,
            ..created(branch)
        };
        let task = store.create_task(|_| passed).unwrap().id;
        store.record_commit(task, commit(hash)).unwrap();
        tasks.push(Conflicting {
            task,
            state: TaskState::Passed,
            commit: Some(hash.to_owned()),
        });
    }
    let after: Vec<_> = tasks.iter().map(|it| it.task).collect();
    let needs_both = TaskCreated {
        after: after.clone(),
        ..created("nook/3")
    };
    let id = store.create_task(|_| needs_both).unwrap().id;
    let conflict = StartConflict {
        tasks,
        files: vec!["code".to_owned()],
    };
    store.record_start_conflict(id, conflict.clone()).unwrap();

    // Something else that happens to one of them solves nothing.
    store.record_note(after[0], note("read me")).unwrap();
    let task = store.task(id).unwrap();
    assert_eq!(task.state, TaskState::Waiting);
    assert_eq!(task.open_conflict(), Some(&conflict));
    assert_eq!(task.turn.unwrap().place, None);

    let again = change(TaskState::Passed, TaskState::Running, "talk");
    store.change_state(after[1], again).unwrap();
    store.record_commit(after[1], commit("c3")).unwrap();
    let corrected = change(TaskState::Running, TaskState::Passed, "corrected");
    store.change_state(after[1], corrected).unwrap();
    let task = store.task(id).unwrap();
    assert_eq!(task.state, TaskState::Queued);
    assert_eq!(task.open_conflict(), None);
    assert_eq!(task.turn.unwrap().place, Some(1));
}
