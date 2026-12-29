//! All of it is recorded, or nothing.

use super::*;
use crate::earlier::event::samples::sample_task_conflict;
use crate::event::{CommitRecorded, PullRequest};
use crate::pull_request::PullRequestStatus;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::stop::StoppedBy;
use crate::store::fixture::{Fixture, change, created};
use crate::task::TaskState;
use crate::transition::Trigger;

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

fn commit(store: &mut EventStore, number: u64, commit: &str) {
    let recorded = CommitRecorded {
        commit: commit.to_owned(),
        created: true,
    };
    let recorded = Event::CommitRecorded(recorded);
    store.record(id(number), recorded).unwrap();
}

fn create(store: &mut EventStore, number: u64, state: TaskState, after: &[u64]) {
    let created = crate::event::TaskCreated {
        after: after.iter().copied().map(id).collect(),
        state,
        ..created(&format!("nook/{number}"))
    };
    store.create_task(|_| created).unwrap();
}

/// Pull request 40 of task 1 has the commit `c2` and is about to be merged. Task 2 is Verifying with
/// the commit `c0ffee`, and task 3 does nothing. Each of `needs` is a task and one that it comes after.
fn store(fixture: &Fixture, needs: &[(u64, u64)]) -> EventStore {
    let mut store = fixture.open();
    let after = |number| -> Vec<u64> {
        let of = needs.iter().filter(|(task, _)| *task == number);
        of.map(|(_, on)| *on).collect()
    };
    // Nobody can need a task that is not there yet, so those come later.
    for (number, state) in [
        (1, TaskState::Running),
        (2, TaskState::Verifying),
        (3, TaskState::Running),
    ] {
        create(&mut store, number, state, &[]);
        let after = after(number);
        assert!(after.iter().all(|on| *on != number));
    }
    for number in [3, 1] {
        let after: Vec<_> = after(number).into_iter().map(id).collect();
        if !after.is_empty() {
            let set = format!(
                "data = json_set(data, '$.after', json('{}')) \
                 WHERE task_id = {number} AND kind = 'task_created'",
                serde_json::to_string(&after).unwrap()
            );
            crate::store::fixture::update_events(&fixture.nook.database(&fixture.project), &set);
        }
    }
    drop(store);
    let mut store = fixture.open();
    commit(&mut store, 1, "c2");
    commit(&mut store, 2, "c0ffee");
    let passes = change(TaskState::Running, TaskState::Passed, "every check passed");
    store.change_state(id(1), passes).unwrap();
    let pull_request = PullRequest {
        commit: "c2".to_owned(),
        ..sample_pull_request()
    };
    store.record_pull_request(id(1), pull_request).unwrap();
    observe(&mut store, "c2");
    store
}

fn observe(store: &mut EventStore, commit: &str) {
    let status = PullRequestStatus {
        commit: commit.to_owned(),
        is_draft: false,
        ..sample_status()
    };
    let observed = Event::PullRequestObserved(Box::new(status));
    store.record(id(1), observed).unwrap();
}

fn other() -> Merging {
    Merging {
        task: id(1),
        pull_request: 40,
        commit: "c2".to_owned(),
    }
}

fn asks() -> StateChanged {
    let trigger = Trigger::ConflictToSolve;
    StateChanged::new(TaskState::Verifying, trigger, "asked".to_owned()).unwrap()
}

fn take(store: &mut EventStore) -> Result<Option<Task>, Error> {
    store.take_in_task(id(2), "main", &other(), sample_task_conflict(), asks())
}

fn count(store: &EventStore) -> usize {
    store.events(id(2)).unwrap().len()
}

#[test]
fn the_dependency_the_conflict_and_the_question_are_recorded_at_once() {
    let fixture = Fixture::new();
    let mut store = store(&fixture, &[]);
    let before = count(&store);

    let task = take(&mut store).unwrap().unwrap();

    assert_eq!(task.state, TaskState::Running);
    assert_eq!(task.after, [id(1)]);
    assert_eq!(task.base_conflict(), Some(&sample_task_conflict()));
    assert!(task.solves_conflict_with().is_some());
    let taken = &task.taken_in[0].taken;
    let expected = TaskTakenIn {
        task: id(1),
        pull_request: 40,
        commit: "c2".to_owned(),
        files: vec!["src/lib.rs".to_owned()],
    };
    assert_eq!(taken, &expected);
    assert_eq!(count(&store), before + 3);
    // A daemon that starts later reads the same.
    drop(store);
    assert_eq!(fixture.open().task(id(2)).unwrap(), task);
}

/// #644, "if the other task needs this one, directly or through others, nothing is taken in"
#[test]
fn nothing_is_recorded_if_the_tasks_would_wait_in_a_circle() {
    for needs in [&[(1, 2)][..], &[(3, 2), (1, 3)]] {
        let fixture = Fixture::new();
        let mut store = store(&fixture, needs);
        let before = count(&store);

        assert_eq!(take(&mut store).unwrap(), None, "{needs:?}");

        assert_eq!(count(&store), before, "{needs:?}");
        let task = store.task(id(2)).unwrap();
        assert_eq!((task.state, &*task.after), (TaskState::Verifying, &[][..]));
    }
}

/// Git takes a while to compare, so all of this can happen meanwhile.
#[test]
fn nothing_is_recorded_if_something_has_changed_since_nook_looked() {
    type Change = fn(&mut EventStore);
    let changes: [(&str, Change); 6] = [
        ("GitHub names another commit", |store| {
            observe(store, "theirs");
        }),
        ("the other one was dropped", |store| {
            let drops = change(TaskState::Passed, TaskState::Dropped, "dropped");
            store.change_state(id(1), drops).unwrap();
        }),
        ("the task has another commit", |store| {
            commit(store, 2, "newer");
        }),
        ("the task was stopped", |store| {
            let stops = change(TaskState::Verifying, TaskState::Error, "stopped");
            store.change_state(id(2), stops).unwrap();
        }),
        ("the task has a pull request", |store| {
            let pull_request = sample_pull_request();
            store.record_pull_request(id(2), pull_request).unwrap();
        }),
        ("it was taken in already", |store| {
            let taken = crate::taken_in::event::samples::sample_taken_in();
            store.record(id(2), Event::TaskTakenIn(taken)).unwrap();
        }),
    ];
    for (why, changes) in changes {
        let fixture = Fixture::new();
        let mut store = store(&fixture, &[]);
        changes(&mut store);
        let before = count(&store);

        assert_eq!(take(&mut store).unwrap(), None, "{why}");
        assert_eq!(count(&store), before, "{why}");
    }
}

#[test]
fn nothing_is_recorded_while_the_project_is_stopped() {
    let fixture = Fixture::new();
    let mut store = store(&fixture, &[]);
    store.stop_project(StoppedBy::User, None).unwrap();
    let before = count(&store);

    let refused = take(&mut store).unwrap_err();

    assert!(matches!(refused, Error::ProjectStopped { .. }), "{refused}");
    assert_eq!(count(&store), before);
}
