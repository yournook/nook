use std::collections::BTreeSet;
use std::time::UNIX_EPOCH;

use super::samples::{queued_and_closed, sample_label, sample_not_dropped};
use super::{CloseRule, ClosedInQueue, Closing, NotDropped, PullRequestState, PullRequestStatus};
use crate::event::{Event, PullRequest, RecordedEvent, Retry, RetryTakenOver, StateChanged};
use crate::issue::Issue;
use crate::protocol::samples::issue::sample_issue;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::repository_with;
use crate::task::samples::task;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

mod next_rule;

pub(super) fn after(task: &Task, event: Event) -> Task {
    let recorded = RecordedEvent {
        seq: 9,
        task: task.id,
        recorded_at: UNIX_EPOCH,
        event,
    };
    Task::after(Some(task.clone()), &recorded).unwrap()
}

fn told(task: &Task, state: PullRequestState) -> Task {
    let status = PullRequestStatus {
        state,
        ..sample_status()
    };
    after(task, Event::PullRequestObserved(Box::new(status)))
}

/// A task in `state` whose pull request was closed.
pub(super) fn closed(state: TaskState) -> Task {
    let open = Event::PullRequestRecorded(sample_pull_request());
    told(&after(&task(state), open), PullRequestState::Closed)
}

pub(super) fn retry(interactive: bool) -> Retry {
    Retry {
        prompt: None,
        agent: "fake".to_owned(),
        interactive,
        fix: Vec::new(),
    }
}

pub(super) fn changed(task: &Task, trigger: Trigger, retry: Option<Retry>) -> Task {
    let mut change = StateChanged::new(task.state, trigger, "why".to_owned()).unwrap();
    change.retry = retry;
    after(task, Event::StateChanged(change))
}

#[test]
fn a_task_waits_for_a_rule_from_the_close_until_the_pull_request_is_open_again() {
    let recorded = Event::PullRequestRecorded(sample_pull_request());
    let open = told(
        &after(&task(TaskState::Passed), recorded),
        PullRequestState::Open,
    );
    assert!(!open.waits_for_a_rule());

    let closed = told(&open, PullRequestState::Closed);
    assert!(closed.waits_for_a_rule());
    assert!(closed.waits_for_a_rule_on(40));
    assert!(!closed.waits_for_a_rule_on(41));

    for state in [PullRequestState::Open, PullRequestState::Merged] {
        assert!(!told(&closed, state).waits_for_a_rule(), "{state:?}");
    }
}

#[test]
fn another_pull_request_ends_the_wait_and_a_later_close_begins_a_new_one() {
    let left = after(
        &closed(TaskState::Passed),
        Event::NotDropped(sample_not_dropped()),
    );
    let another = PullRequest {
        number: 41,
        ..sample_pull_request()
    };
    let another = after(&left, Event::PullRequestRecorded(another));
    assert_eq!(another.closing, None);

    let closed = told(&another, PullRequestState::Closed);
    assert_eq!(closed.closing.as_deref(), Some(&Closing::default()));
}

#[test]
fn what_was_left_to_a_person_stays_when_github_says_something_new() {
    let left = after(
        &closed(TaskState::Passed),
        Event::NotDropped(sample_not_dropped()),
    );
    let told = told(&left, PullRequestState::Closed);
    let expected = Closing {
        left: vec![sample_not_dropped()],
    };
    assert_eq!(told.closing.as_deref(), Some(&expected));
}

/// An issue in the repository of the sample pull request, or in the one with this name.
fn from_issue(task: &Task, repository: &str) -> Task {
    let issue = Issue {
        number: 52,
        url: format!("https://github.com/{repository}/issues/52"),
        ..sample_issue()
    };
    Task {
        issue: Some(issue),
        ..task.clone()
    }
}

#[test]
fn a_task_names_the_rules_that_can_drop_it_and_those_that_were_refused() {
    let rules = |task: &Task| {
        let rules = task.drop_rules().into_iter();
        rules
            .map(|known| (known.rule, known.refused))
            .collect::<Vec<_>>()
    };
    let not_planned = CloseRule::IssueNotPlanned { issue: 52 };
    let repository = repository_with(&sample_pull_request()).unwrap();
    let closed = closed(TaskState::Passed);
    let open = told(&closed, PullRequestState::Open);
    assert_eq!(rules(&from_issue(&open, &repository)), []);
    let elsewhere = from_issue(&closed, "yournook/elsewhere");
    assert_eq!(rules(&elsewhere), [(CloseRule::Label, false)]);

    let task = from_issue(&closed, &repository);
    // Another person can still close the issue.
    let unclear = after(&task, Event::NotDropped(sample_not_dropped()));
    let both = [(CloseRule::Label, false), (not_planned, false)];
    assert_eq!(rules(&unclear), both);
    let refused = NotDropped {
        refused: true,
        ..sample_not_dropped()
    };
    let refused = after(&unclear, Event::NotDropped(refused));
    let one = [(CloseRule::Label, false), (not_planned, true)];
    assert_eq!(rules(&refused), one);
    assert_eq!(rules(&told(&refused, PullRequestState::Closed)), one);
}

#[test]
fn only_a_person_who_has_it_done_again_or_closes_it_ends_the_wait() {
    let passed = closed(TaskState::Passed);
    for trigger in [Trigger::Fix, Trigger::FixAtLimit] {
        let again = changed(&passed, trigger, Some(retry(false)));
        assert_eq!(again.closing, None, "{trigger:?}");
        // The label can still be there when that run ends.
        let told = told(&again, PullRequestState::Closed);
        assert_eq!(told.closing, None, "{trigger:?}");
    }
    assert_eq!(changed(&passed, Trigger::Drop, None).closing, None);

    let failed = closed(TaskState::Failed);
    let by_nook = changed(&failed, Trigger::AutoRetry, Some(retry(false)));
    assert!(by_nook.closing.is_some());
    // Nothing decides about a task in which something runs.
    assert!(!by_nook.waits_for_a_rule());

    // Nobody decided anything when a limit is over either. A task that waits for a slot then can
    // still be dropped.
    let stopped = closed(TaskState::Error);
    for (trigger, waits) in [
        (Trigger::ConditionMet, false),
        (Trigger::ConditionMetAtLimit, true),
    ] {
        let resumed = changed(&stopped, trigger, Some(retry(false)));
        assert!(resumed.closing.is_some(), "{trigger:?}");
        assert_eq!(resumed.waits_for_a_rule(), waits, "{trigger:?}");
    }
    let queued = changed(&failed, Trigger::AutoRetryAtLimit, Some(retry(false)));
    assert!(queued.waits_for_a_rule());
    assert!(!told(&queued, PullRequestState::Open).waits_for_a_rule());
    let taken_over = after(&queued, Event::RetryTakenOver(RetryTakenOver::default()));
    assert_eq!(taken_over.closing, None, "a person made it theirs");
    let by_a_person = changed(&failed, Trigger::RetryAtLimit, Some(retry(false)));
    assert!(!by_a_person.waits_for_a_rule());
    let resumed = changed(&stopped, Trigger::Resume, Some(retry(false)));
    assert_eq!(resumed.closing, None, "a person resumed it");
}

#[test]
fn a_queued_task_is_held_until_no_rule_asks_for_its_drop_and_for_good_after_a_refusal() {
    let [held, refused] = queued_and_closed();
    let (unknown, cleared) = (BTreeSet::new(), BTreeSet::from([held.id]));
    assert!(held.held_by_rule(&unknown) && !held.held_by_rule(&cleared));
    assert!(refused.held_by_rule(&unknown) && refused.held_by_rule(&cleared));
    assert!(!held.is_left_in_the_queue() && refused.is_left_in_the_queue());
    assert!(!held.needs_person() && refused.needs_person());

    // Neither a person who queued it nor an open pull request leaves anything to a rule.
    let failed = closed(TaskState::Failed);
    let by_a_person = changed(&failed, Trigger::RetryAtLimit, Some(retry(false)));
    assert!(!by_a_person.held_by_rule(&unknown));
    // Also if it was closed only after they had decided.
    let open = told(&by_a_person, PullRequestState::Open);
    let closed_later = told(&open, PullRequestState::Closed);
    assert!(closed_later.closing.is_some() && !closed_later.waits_for_a_rule());
    assert!(!closed_later.held_by_rule(&unknown));
    let open = told(&refused, PullRequestState::Open);
    assert!(!open.held_by_rule(&unknown));
    assert!(!open.is_left_in_the_queue());
    // A stopped task can be refused too, and nothing of it is in the queue.
    let left = NotDropped {
        refused: true,
        ..sample_not_dropped()
    };
    let stopped = after(&failed, Event::NotDropped(left));
    assert!(!stopped.is_left_in_the_queue());
}

/// Which of the two states it has comes from other tasks, and changes nothing about this.
#[test]
fn what_the_close_means_for_a_start_is_the_same_while_other_tasks_come_first() {
    let [held, refused] = queued_and_closed();
    for (queued, means) in [
        (&held, ClosedInQueue::Held),
        (&refused, ClosedInQueue::Refused),
    ] {
        let waiting = changed(queued, Trigger::DependencyOpen, None);
        assert_eq!(waiting.state, TaskState::Waiting);
        for task in [queued, &waiting] {
            let state = task.state;
            assert_eq!(task.closed_in_queue(), Some(means), "{state}");
            let is_refused = means == ClosedInQueue::Refused;
            assert_eq!(task.is_left_in_the_queue(), is_refused, "{state}");
            assert!(task.held_by_rule(&BTreeSet::new()), "{state}");
            let open = told(task, PullRequestState::Open);
            assert_eq!(open.closed_in_queue(), None, "{state}");
        }
    }
    // Nothing waits here, or a person wants it.
    let failed = closed(TaskState::Failed);
    assert_eq!(failed.closed_in_queue(), None);
    let by_a_person = changed(&failed, Trigger::RetryAtLimit, Some(retry(false)));
    let open = told(&by_a_person, PullRequestState::Open);
    let closed_later = told(&open, PullRequestState::Closed);
    assert!(closed_later.closing.is_some());
    assert_eq!(closed_later.closed_in_queue(), None);
}

#[test]
fn a_task_names_the_rule_only_while_it_is_dropped_by_it() {
    let mut change = StateChanged::new(TaskState::Passed, Trigger::Drop, "why".to_owned()).unwrap();
    change.rule = Some(Box::new(sample_label()));
    let dropped = after(&closed(TaskState::Passed), Event::StateChanged(change));
    assert_eq!(dropped.dropped_by.as_deref(), Some(&sample_label()));
    let again = changed(&dropped, Trigger::Retry, Some(retry(false)));
    assert_eq!(again.dropped_by, None);
}

#[test]
fn a_conversation_and_a_recheck_decide_nothing() {
    let passed = closed(TaskState::Passed);
    let talks = changed(&passed, Trigger::Talk, Some(retry(true)));
    assert!(talks.closing.is_some());
    assert!(!talks.waits_for_a_rule());
    assert!(!talks.waits_for_a_rule_on(40));
    // What is known about it can still be recorded, until somebody decides.
    assert!(talks.is_undecided_on(40));
    assert!(!talks.is_undecided_on(41));
    assert!(!told(&talks, PullRequestState::Open).is_undecided_on(40));

    let checked = changed(&closed(TaskState::Failed), Trigger::Recheck, None);
    assert!(checked.closing.is_some());

    // Nook asks the agent to solve a conflict before the gates, and no person has decided.
    let verifying = closed(TaskState::Verifying);
    let solves = changed(&verifying, Trigger::ConflictToSolve, Some(retry(false)));
    assert!(solves.closing.is_some());
}

#[test]
fn a_task_whose_pull_request_is_open_has_nothing_to_leave() {
    let open = after(
        &task(TaskState::Passed),
        Event::PullRequestRecorded(sample_pull_request()),
    );
    let after = after(&open, Event::NotDropped(sample_not_dropped()));
    assert_eq!(after.closing, None);
}

#[test]
fn a_rule_names_what_was_done_and_by_whom() {
    assert_eq!(
        sample_label().to_string(),
        "PR #40 was closed, and it has the label \"nook: wontfix\" from mika"
    );
    let mut issue = sample_not_dropped().rule;
    assert_eq!(
        issue.to_string(),
        "PR #40 was closed, and issue #52 was closed as not planned"
    );
    issue.by = Some("noor".to_owned());
    assert_eq!(
        issue.to_string(),
        "PR #40 was closed, and issue #52 was closed as not planned by noor"
    );
}
