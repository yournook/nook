use super::{StateChanged, Unused};
use crate::event::Event;
use crate::store::fixture::{self, Fixture, created, recorded};
use crate::task::Task;
use crate::task::TaskState::{
    self, Error, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
};

fn change(from: TaskState, to: TaskState) -> StateChanged {
    fixture::change(from, to, "test")
}

#[test]
fn a_change_that_brings_a_task_back_is_by_the_user_and_has_the_state_from_before() {
    let failed = change(Verifying, Failed);
    assert!(!failed.is_by_user(true));
    assert_eq!(failed.previous_state(), Verifying);

    let back = StateChanged {
        back_from: Some(NeedsReview),
        ..change(Running, Failed)
    };
    assert!(back.is_by_user(true));
    assert_eq!(back.previous_state(), NeedsReview);

    for (unused, is_by_user) in [(Unused::NotStarted, false), (Unused::DidNothing, true)] {
        let back = back.clone().with_unused(Some(unused));
        assert_eq!(back.is_by_user(true), is_by_user, "{unused:?}");
    }
}

#[test]
fn a_run_starts_when_a_task_that_has_ended_is_active_again() {
    for (from, to, starts) in [
        (Running, Verifying, false),
        (Verifying, Failed, false),
        (Failed, Verifying, true),
        (NeedsReview, Verifying, true),
        (Error, Verifying, true),
        (NeedsReview, Passed, false),
        (Failed, Preparing, true),
        (Error, Queued, true),
        (Queued, Preparing, false),
        (Verifying, Running, true),
        (Verifying, Verifying, false),
        (Preparing, Running, false),
    ] {
        assert_eq!(change(from, to).starts_run(), starts, "{from} to {to}");
    }
}

/// A conversation begins in Running too, but only of a task that had ended.
#[test]
fn nook_asks_the_agent_to_solve_a_conflict_from_verifying_and_that_is_no_conversation() {
    for (from, to, asks, talks) in [
        (Verifying, Running, true, false),
        (Passed, Running, false, true),
        (Error, Running, false, true),
        (Preparing, Running, false, false),
        (Running, Verifying, false, false),
        (Failed, Preparing, false, false),
    ] {
        let change = change(from, to);
        let found = (change.asks_to_solve(), change.starts_conversation());
        assert_eq!(found, (asks, talks), "{from} to {to}");
        assert!(!change.is_by_nook(), "{from} to {to}");
    }
}

#[test]
fn a_task_counts_its_runs() {
    let changes = [
        (Running, Verifying),
        (Verifying, Failed),
        (Failed, Verifying),
        (Verifying, NeedsReview),
        (NeedsReview, Verifying),
        (Verifying, Error),
    ];
    let changes = { changes.into_iter() }.map(|(from, to)| change(from, to));
    let created = Event::TaskCreated(created("nook/1"));
    let events = [created]
        .into_iter()
        .chain(changes.map(Event::StateChanged));

    let mut task = None;
    let runs: Vec<u32> = recorded(events)
        .iter()
        .map(|event| {
            task = Task::after(task.take(), event);
            task.as_ref().unwrap().runs
        })
        .collect();

    assert_eq!(runs, [1, 1, 1, 2, 2, 3, 3]);
}

#[test]
fn the_title_of_a_task_is_kept() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let title = Some("Fix \"it\"".parse().unwrap());
    let with_title = created("nook/1").with_title(title.clone());
    store.create_task(|_| with_title).unwrap();
    store.create_task(|_| created("nook/2")).unwrap();

    let tasks = store.tasks().unwrap();
    assert_eq!(tasks[0].given_title, title);
    assert_eq!(tasks[1].given_title, None);
    assert_eq!(fixture.open().tasks().unwrap(), tasks);
}
