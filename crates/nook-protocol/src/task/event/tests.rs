use super::{StateChanged, Unused};
use crate::event::Event;
use crate::event::samples::{self, created, recorded};
use crate::limit_wait::LimitStep;
use crate::task::Task;
use crate::task::TaskState::{
    self, Error, Failed, NeedsReview, Passed, Preparing, Queued, Running, Verifying,
};

fn change(from: TaskState, to: TaskState) -> StateChanged {
    samples::change(from, to, "test")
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
fn a_task_counts_the_last_runs_that_nobody_asked_for() {
    let retry = StateChanged {
        auto_retry: true,
        ..change(Failed, Preparing)
    };
    let after_limit = StateChanged {
        limit_step: Some(LimitStep::Over),
        ..change(Error, Queued)
    };
    let update = StateChanged {
        auto_update: true,
        ..change(Passed, Verifying)
    };
    let mut task = crate::task::samples::task(Running);
    for (change, unasked_runs) in [
        (change(Running, Verifying), 0),
        (change(Verifying, Running), 1),
        (change(Running, Verifying), 1),
        (retry, 2),
        (after_limit, 3),
        (change(Queued, Preparing), 3),
        (update, 4),
        (change(Passed, Verifying), 0),
    ] {
        let event = recorded([Event::StateChanged(change.clone())]);
        task = Task::after(Some(task), &event[0]).unwrap();
        assert_eq!(task.unasked_runs, unasked_runs, "{change:?}");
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

/// The agent can have run a command that says the same as nook.
#[test]
fn what_nook_adds_to_a_reason_comes_before_what_the_agent_did_last() {
    let did = r#"; what it did last, the latest first: command "ls; the user stopped the task""#;
    let why = "the agent timed out after 5s";
    for list in [did, ""] {
        let mut end = change(Running, Error);
        end.reason = format!("{why}{list}");
        assert_eq!(end.end_before_stop(), None, "{list}");

        end.stop_by_user();
        end.add_to_reason("; the index is locked");
        let stopped = "; the user stopped the task; the index is locked";
        assert_eq!(end.reason, format!("{why}{stopped}{list}"));
        let before = format!("{why}; the index is locked{list}");
        assert_eq!(end.end_before_stop(), Some(before));
    }
}
