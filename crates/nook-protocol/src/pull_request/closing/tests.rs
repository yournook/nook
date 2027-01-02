use super::samples::{after, changed, closed, left_in_the_queue, retry, told};
use crate::earlier::event::Update;
use crate::earlier::event::samples::sample_built_on;
use crate::event::{Event, PullRequest};
use crate::pull_request::event::samples::sample_pull_request;
use crate::pull_request::{BaseBranch, PullRequestState};
use crate::task::TaskState;
use crate::task::samples::task;
use crate::transition::Trigger;

#[test]
fn a_person_has_to_decide_from_the_close_until_the_pull_request_is_open_again() {
    let recorded = Event::PullRequestRecorded(sample_pull_request());
    let open = told(
        &after(&task(TaskState::Passed), recorded),
        PullRequestState::Open,
    );
    assert!(!open.closed_undecided);

    let closed = told(&open, PullRequestState::Closed);
    assert!(closed.closed_undecided);
    for state in [PullRequestState::Open, PullRequestState::Merged] {
        assert!(!told(&closed, state).closed_undecided, "{state:?}");
    }
}

#[test]
fn another_pull_request_ends_it_and_a_later_close_begins_it_anew() {
    let another = PullRequest {
        number: 41,
        ..sample_pull_request()
    };
    let another = after(
        &closed(TaskState::Passed),
        Event::PullRequestRecorded(another),
    );
    assert!(!another.closed_undecided);
    assert!(told(&another, PullRequestState::Closed).closed_undecided);
}

#[test]
fn only_a_person_who_has_it_done_again_or_closes_it_has_decided() {
    let passed = closed(TaskState::Passed);
    for trigger in [Trigger::Fix, Trigger::FixAtLimit] {
        let again = changed(&passed, trigger, Some(retry(false)));
        assert!(!again.closed_undecided, "{trigger:?}");
        // GitHub still says it when that run ends.
        let told = told(&again, PullRequestState::Closed);
        assert!(!told.closed_undecided, "{trigger:?}");
    }
    assert!(!changed(&passed, Trigger::Drop, None).closed_undecided);

    // What Nook begins by itself decides nothing.
    let failed = closed(TaskState::Failed);
    let stopped = closed(TaskState::Error);
    for (task, trigger) in [
        (&failed, Trigger::AutoRetry),
        (&failed, Trigger::AutoRetryAtLimit),
        (&stopped, Trigger::ConditionMet),
        (&stopped, Trigger::ConditionMetAtLimit),
    ] {
        let by_nook = changed(task, trigger, Some(retry(false)));
        assert!(by_nook.closed_undecided, "{trigger:?}");
    }
    for (task, trigger) in [
        (&failed, Trigger::RetryAtLimit),
        (&stopped, Trigger::Resume),
    ] {
        let by_a_person = changed(task, trigger, Some(retry(false)));
        assert!(!by_a_person.closed_undecided, "{trigger:?}");
    }
}

#[test]
fn a_conversation_a_recheck_and_a_conflict_that_nook_lets_solve_decide_nothing() {
    let talks = Trigger::Talk;
    let talks = changed(&closed(TaskState::Passed), talks, Some(retry(true)));
    assert!(talks.closed_undecided);
    let checked = changed(&closed(TaskState::Failed), Trigger::Recheck, None);
    assert!(checked.closed_undecided);
    let verifying = closed(TaskState::Verifying);
    let solves = changed(&verifying, Trigger::ConflictToSolve, Some(retry(false)));
    assert!(solves.closed_undecided);
}

#[test]
fn an_update_that_a_person_asked_for_decides_and_the_base_branch_does_not() {
    let passed = closed(TaskState::Passed);
    let prepared = |base: Option<BaseBranch>| {
        let update = Update {
            commit: "c0ffee".to_owned(),
            built_on: sample_built_on(),
            merged: "m3r6e".to_owned(),
            base,
            for_pull_request: false,
            by_person: false,
        };
        after(&passed, Event::UpdatePrepared(Box::new(update)))
    };
    assert!(!prepared(None).closed_undecided);

    let with_base = prepared(Some("main".into()));
    assert!(with_base.closed_undecided);
    let taken = after(&with_base, Event::ChangesTaken(sample_built_on()));
    assert!(taken.closed_undecided);
}

#[test]
fn a_task_that_nook_queued_is_left_until_a_person_decides_or_the_pull_request_is_open_again() {
    let left = left_in_the_queue();
    assert!(left.is_left_in_the_queue() && left.needs_person());
    assert!(!told(&left, PullRequestState::Open).is_left_in_the_queue());

    // Which of the two states it has comes from other tasks.
    let waiting = changed(&left, Trigger::DependencyOpen, None);
    assert_eq!(waiting.state, TaskState::Waiting);
    assert!(waiting.is_left_in_the_queue() && waiting.needs_person());

    let failed = closed(TaskState::Failed);
    assert!(!failed.is_left_in_the_queue());

    // A person wants it, also if it was closed only after they had decided.
    let by_a_person = changed(&failed, Trigger::RetryAtLimit, Some(retry(false)));
    assert!(!by_a_person.is_left_in_the_queue());
    let open = told(&by_a_person, PullRequestState::Open);
    let closed_later = told(&open, PullRequestState::Closed);
    assert!(closed_later.closed_undecided && !closed_later.is_left_in_the_queue());
}
