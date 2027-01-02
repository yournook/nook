use super::event::ReasonsSeen;
use super::{MOST, ReasonId, StandsOut, next_unseen};
use crate::cause::{Cause, CauseKind};
use crate::event::samples::change;
use crate::event::{Event, RecordedEvent, Signal, SignalKind};
use crate::protocol::samples::status::sample_details;
use crate::pull_request::PullRequestCheckOutcome;
use crate::pull_request::event::samples::sample_status;
use crate::task::samples::task;
use crate::task::{Task, TaskState};
use std::time::UNIX_EPOCH;

fn signal(detail: &str) -> ReasonId {
    ReasonId::of_signal(&Signal {
        kind: SignalKind::HighRisk,
        subject: None,
        detail: detail.to_owned(),
    })
}

fn apply(task: Task, event: Event) -> Task {
    let recorded = RecordedEvent {
        seq: 9,
        task: task.id,
        recorded_at: UNIX_EPOCH,
        event,
    };
    Task::after(Some(task), &recorded).unwrap()
}

fn see(task: Task, reasons: &[&ReasonId]) -> Task {
    let reasons = reasons.iter().copied().cloned().collect();
    apply(task, Event::ReasonsSeen(ReasonsSeen { reasons }))
}

/// Protects `docs/task-model.md#what-was-seen`.
#[test]
fn a_reason_is_seen_in_its_run_and_only_with_what_was_said() {
    let (first, other) = (signal("src/a.rs is risky"), signal("src/b.rs is risky"));
    let mut task = task(TaskState::NeedsReview);
    assert_eq!(
        task.not_seen(vec![first.clone(), other.clone()]),
        [first.clone(), other.clone()]
    );
    task = see(task, &[&first]);
    assert_eq!(
        (task.was_seen(&first), task.was_seen(&other)),
        (true, false)
    );
    let left = task.not_seen(vec![first.clone(), other.clone()]);
    assert_eq!(left, std::slice::from_ref(&other));

    let decided = change(TaskState::NeedsReview, TaskState::Failed, "no");
    task = apply(task, Event::StateChanged(decided));
    assert!(task.was_seen(&first), "nothing ran");
    let again = change(TaskState::Failed, TaskState::Queued, "again");
    task = apply(task, Event::StateChanged(again));
    assert!(!task.was_seen(&first));
}

#[test]
fn no_more_than_the_most_are_remembered() {
    let mut task = task(TaskState::NeedsReview);
    let many = (0..MOST - 1).map(|at| signal(&at.to_string())).collect();
    task.seen_reasons = task.not_seen(many);
    assert_eq!(task.seen_reasons.len(), MOST - 1);
    let more = vec![signal("a"), signal("b")];
    assert_eq!(task.not_seen(more), [signal("a")]);
}

#[test]
fn the_next_job_that_fails_is_another_reason() {
    let cause = |kind| Cause {
        kind,
        text: String::new(),
        detail: Some("test".to_owned()),
        over_at: None,
        look_at: Vec::new(),
    };
    let mut before = sample_details();
    let mut status = sample_status();
    status.checks[0].outcome = PullRequestCheckOutcome::Failed;
    before.pull_request_status = Some(status);
    let mut after = before.clone();
    let status = after.pull_request_status.as_mut().unwrap();
    status.checks[0].url = Some("https://github.com/yournook/app/runs/2".to_owned());
    status.reviews.clear();
    for kind in [CauseKind::CiFailed, CauseKind::ChangesRequested] {
        let [before, after] = [&before, &after].map(|it| ReasonId::of_cause(it, &cause(kind)));
        assert_ne!(before, after, "{kind:?}");
    }
    let rejected = cause(CauseKind::Rejected);
    let [before, after] = [&before, &after].map(|it| ReasonId::of_cause(it, &rejected));
    assert_eq!(before, after);
}

/// Protects `docs/terminal-ui/review.md#what-enter-does`.
#[test]
fn one_button_stands_out() {
    let of = StandsOut::of;
    let (reject, next) = (
        |notes| StandsOut::Reject { notes },
        |thing| StandsOut::Next { thing },
    );
    assert_eq!(of(2, true, &[true, false], Some(0)), reject(2));
    assert_eq!(of(2, false, &[true, false], Some(0)), next(1));
    assert_eq!(of(0, true, &[true, false], Some(0)), next(1));
    assert_eq!(of(0, true, &[true, true], Some(0)), StandsOut::GoOn);
}

#[test]
fn the_next_to_look_at_comes_after_the_current_one_and_around_the_end() {
    assert_eq!(next_unseen(&[false, false], None), Some(0));
    assert_eq!(next_unseen(&[false, false, false], Some(1)), Some(2));
    assert_eq!(next_unseen(&[false, true, false], Some(2)), Some(0));
    assert_eq!(next_unseen(&[true, false], Some(1)), None, "it is shown");
    assert_eq!(next_unseen(&[], None), None);
}
