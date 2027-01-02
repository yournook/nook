//! How long a turn lasts, and what ends it.

use std::iter;

use super::*;
use crate::cause::ActionKind;
use crate::check::event::samples::sample_result;
use crate::event::{
    CheckOutcome, CheckResult, CommitRecorded, PullRequest, RecordedEvent, StateChanged,
};
use crate::pull_request::event::samples::sample_merge_failed;
use crate::retry::auto::samples::will_be_retried;

fn minutes(after: u64) -> SystemTime {
    now() + Duration::from_mins(after)
}

fn at(task: &Task, minute: u64, events: impl IntoIterator<Item = Event>) -> Task {
    let numbered = (100 + minute * 10..).zip(events);
    let recorded = numbered.map(|(seq, event)| RecordedEvent {
        seq,
        task: task.id,
        recorded_at: minutes(minute),
        event,
    });
    let after = { recorded.into_iter() }
        .try_fold(task.clone(), |task, event| Task::after(Some(task), &event));
    after.unwrap()
}

fn changed(from: TaskState, to: TaskState) -> Event {
    Event::StateChanged(change(from, to, "why"))
}

fn update(merged: &str, tip: &str, by_person: bool) -> Event {
    let Event::UpdatePrepared(update) = prepared(merged, true) else {
        unreachable!()
    };
    let mut update = *update;
    tip.clone_into(&mut update.built_on.start);
    Event::UpdatePrepared(Box::new(Update {
        by_person,
        ..update
    }))
}

fn pushed(commit: &str) -> Event {
    Event::PullRequestRecorded(PullRequest {
        commit: commit.to_owned(),
        ..sample_pull_request()
    })
}

fn result(outcome: CheckOutcome) -> Event {
    Event::CheckResult(CheckResult {
        outcome,
        ..sample_result()
    })
}

/// The gates of a run that only merged `tip`, and how they end.
fn gates(from: TaskState, update: Event, merged: &str, to: TaskState) -> [Event; 5] {
    let outcome = if to == TaskState::Passed {
        CheckOutcome::Passed
    } else {
        CheckOutcome::Failed
    };
    [
        update,
        changed(from, TaskState::Verifying),
        Event::CommitRecorded(CommitRecorded {
            commit: merged.to_owned(),
            created: false,
        }),
        result(outcome),
        changed(TaskState::Verifying, to),
    ]
}

fn passes(task: &Task, minute: u64, merged: &str) -> Task {
    let update = update(merged, "t1p", false);
    let gates = gates(TaskState::Passed, update, merged, TaskState::Passed);
    at(task, minute, gates)
}

fn is_pushed(task: &Task, minute: u64) -> Task {
    let commit = task.commit.clone().unwrap();
    at(task, minute, [pushed(&commit)])
}

fn says(task: &Task, rules: Rules) -> Task {
    let status = PullRequestStatus {
        commit: task.commit.clone().unwrap(),
        ..status(rules)
    };
    Task {
        pull_request_status: Some(status),
        ..task.clone()
    }
}

/// It got the base branch right away, and the push was in minute 10.
fn in_turn(number: u64) -> Task {
    is_pushed(&passes(&behind(number), 0, "m1"), 10)
}

fn checks_run(task: &Task) -> Task {
    told(says(task, Rules::Unknown), |it| {
        it.checks = vec![check(PullRequestCheckOutcome::Running)];
    })
}

#[test]
fn a_turn_is_over_an_hour_after_the_push() {
    let first = in_turn(1);
    let turn = Some(BaseTurn::Now { since: now() });
    for first in [
        checks_run(&first),
        says(&first, Rules::Met),
        first.clone(),
        says(&first, Rules::Unknown),
    ] {
        let tasks = [first, behind(2)];
        let waits = [turn, Some(after_turn(1, now()))];
        assert_eq!(turns_at(minutes(69), &tasks), waits);
        assert_eq!(turns_at(minutes(70), &tasks), [None, NEXT]);
    }
    // This one can be merged without that Nook did anything.
    let ready = is_pushed(&task(1, Rules::Met, false), 10);
    let tasks = [says(&ready, Rules::Met), behind(2)];
    let waits = [None, Some(after_turn(1, minutes(10)))];
    assert_eq!(turns_at(minutes(69), &tasks), waits);
    assert_eq!(turns_at(minutes(70), &tasks), [None, NEXT]);
}

#[test]
fn a_merge_that_failed_ends_the_turn() {
    let failed = Event::MergeFailed(sample_merge_failed());
    for first in [in_turn(1), is_pushed(&behind(1), 10)] {
        let first = at(&says(&first, Rules::Met), 11, [failed.clone()]);
        assert_eq!(turns_at(minutes(11), &[first, behind(2)]), [None, NEXT]);
    }
}

#[test]
fn a_push_that_failed_for_good_holds_up_nobody() {
    let first = passes(&behind(1), 0, "m1");
    let failed = |tries_again| PushFailed {
        tries_again,
        ..sample_push_failed()
    };
    let passing = at(&first, 1, [Event::PushFailed(failed(true))]);
    let waits = Some(after_turn(1, now()));
    assert_eq!(turns(&[behind(2), passing])[0], waits);
    let for_good = at(&first, 1, [Event::PushFailed(failed(false))]);
    assert_eq!(turns(&[behind(2), for_good])[0], NEXT);
}

#[test]
fn after_its_turn_a_task_goes_to_the_end_of_the_row() {
    let first = says(&in_turn(1), Rules::Behind);
    let waiting = |number, minute| says(&is_pushed(&behind(number), minute), Rules::Behind);
    let tasks = [first.clone(), waiting(2, 30), waiting(3, 71)];
    let in_turn = [NEXT, Some(after_turn(1, now())), Some(after_turn(1, now()))];
    assert_eq!(turns_at(minutes(69), &tasks), in_turn);
    let second = [Some(after(2)), NEXT, Some(after(2))];
    assert_eq!(turns_at(minutes(75), &tasks), second);
    let without_second = [first.clone(), waiting(3, 71)];
    assert_eq!(
        turns_at(minutes(75), &without_second),
        [NEXT, Some(after(1))]
    );

    let failed = at(&first, 20, [Event::MergeFailed(sample_merge_failed())]);
    let tasks = [failed, waiting(2, 15), waiting(3, 25)];
    let second = [Some(after(2)), NEXT, Some(after(2))];
    assert_eq!(turns_at(minutes(40), &tasks), second);
    assert_eq!(
        turns_at(minutes(40), &[tasks[0].clone(), tasks[2].clone()]),
        [NEXT, Some(after(1))]
    );
}

#[test]
fn a_turn_goes_on_if_the_base_branch_moves_again_within_it() {
    let since = |task: &Task, minute| {
        let task = checks_run(task);
        turns_at(minutes(minute), &[task])[0]
    };
    let again = is_pushed(&passes(&says(&in_turn(1), Rules::Behind), 30, "m2"), 40);
    assert_eq!(since(&again, 99), Some(BaseTurn::Now { since: now() }));
    let anew = is_pushed(&passes(&says(&in_turn(1), Rules::Behind), 80, "m2"), 90);
    let turn = BaseTurn::Now { since: minutes(80) };
    assert_eq!(since(&anew, 99), Some(turn));
}

/// The gates of a task end so after Nook, or a person, merged `tip`.
fn ends(number: u64, minute: u64, tip: &str, by_person: bool, to: TaskState) -> Task {
    let merged = format!("m{number}{minute}");
    let update = update(&merged, tip, by_person);
    let run = gates(TaskState::Passed, update, &merged, to);
    at(&behind(number), minute, run)
}

fn base_at(task: &Task, tip: &str) -> Task {
    told(task.clone(), |it| it.base_commit = Some(tip.to_owned()))
}

#[test]
fn no_second_task_fails_for_a_broken_base_branch() {
    let waits = base_at(&behind(2), "t1p");
    let broken = Some(BaseTurn::Broken { task: id(1) });
    for state in [TaskState::Failed, TaskState::NeedsReview] {
        let first = ends(1, 0, "t1p", false, state);
        let tasks = [first.clone(), waits.clone(), base_at(&behind(3), "t1p")];
        assert_eq!(turns(&tasks), [None, broken, broken], "{state}");

        let moved = base_at(&behind(2), "n3w");
        assert_eq!(turns(&[first.clone(), moved]), [None, NEXT]);
        let other = told(waits.clone(), |it| it.base = "release".into());
        assert_eq!(turns(&[first.clone(), other]), [None, NEXT]);
        let dropped = Task {
            state: TaskState::Dropped,
            ..first
        };
        assert_eq!(turns(&[dropped, waits.clone()]), [None, NEXT]);
    }
    // That says something about the task, and nothing about the base branch.
    let [prepared, begins, commit, _, ends] = gates(
        TaskState::Passed,
        update("m1", "t1p", false),
        "m1",
        TaskState::NeedsReview,
    );
    let passed = result(CheckOutcome::Passed);
    let signals = at(&behind(1), 0, [prepared, begins, commit, passed, ends]);
    assert_eq!(turns(&[signals, waits.clone()]), [None, NEXT]);
    let interrupted = self::ends(1, 0, "t1p", false, TaskState::Error);
    assert_eq!(turns(&[interrupted, waits]), [None, NEXT]);
}

#[test]
fn a_person_lets_the_others_go_on_with_a_broken_base_branch() {
    let first = ends(1, 0, "t1p", false, TaskState::Failed);
    let waits = base_at(&behind(2), "t1p");
    let broken = |task| Some(BaseTurn::Broken { task: id(task) });
    let runs = [
        update("m3", "t1p", true),
        changed(TaskState::Passed, TaskState::Verifying),
    ];
    let asked = Task {
        state: TaskState::Verifying,
        ..at(&behind(3), 5, runs)
    };
    let tasks = [first.clone(), waits.clone(), asked];
    assert_eq!(
        turns_at(minutes(5), &tasks)[1],
        Some(after_turn(3, minutes(5)))
    );

    let blocked = |task: &Task| says(&is_pushed(task, 10), Rules::Blocked);
    let passed = blocked(&ends(3, 5, "t1p", true, TaskState::Passed));
    assert_eq!(turns(&[first.clone(), waits.clone(), passed])[1], NEXT);
    let by_nook = blocked(&ends(3, 5, "t1p", false, TaskState::Passed));
    assert_eq!(
        turns(&[first.clone(), waits.clone(), by_nook])[1],
        broken(1)
    );
    let elsewhere = ends(3, 5, "t1p", true, TaskState::Passed);
    let elsewhere = told(blocked(&elsewhere), |it| it.base = "release".into());
    assert_eq!(
        turns(&[first.clone(), waits.clone(), elsewhere])[1],
        broken(1)
    );
    let failed = ends(3, 5, "t1p", true, TaskState::Failed);
    assert_eq!(turns(&[first.clone(), waits.clone(), failed])[1], broken(3));

    // The gates pass in the end, or a person accepts what they say.
    let verdicts = [
        changed(TaskState::Failed, TaskState::Passed),
        changed(TaskState::NeedsReview, TaskState::Passed),
    ];
    for verdict in verdicts {
        let first = blocked(&at(&first, 9, [verdict]));
        assert_eq!(turns(&[first, waits.clone()])[1], NEXT);
    }
    // Its agent worked around it, and the others would still fail.
    let fixed = [
        changed(TaskState::Queued, TaskState::Running),
        changed(TaskState::Running, TaskState::Verifying),
        changed(TaskState::Verifying, TaskState::Passed),
    ];
    let fixed = blocked(&at(&first, 9, fixed));
    assert_eq!(turns(&[fixed, waits])[1], broken(1));
}

#[test]
fn a_person_can_update_a_task_that_did_not_pass_with_the_base_branch() {
    let is_possible = |task: &Task| {
        let update = task.allows(ActionKind::Update);
        assert_eq!(task.may_bring_base_in(), update);
        assert_eq!(task.base_for_update().is_some(), update);
        update
    };
    for state in [TaskState::Failed, TaskState::NeedsReview] {
        let task = ends(1, 0, "t1p", false, state);
        assert!(is_possible(&task), "{state}");
        let other = Task {
            commit: Some("07he2".to_owned()),
            ..task.clone()
        };
        assert!(!is_possible(&other), "its last run did something else");
        let closed = told(task.clone(), |it| it.state = PullRequestState::Closed);
        assert!(!is_possible(&closed));
        let by_hand = Task {
            by_hand: Some(Box::new(crate::by_hand::samples::sample_by_hand())),
            ..task
        };
        assert!(!is_possible(&by_hand));
    }
    let review = ends(1, 0, "t1p", false, TaskState::NeedsReview);
    let rejects = changed(TaskState::NeedsReview, TaskState::Failed);
    assert!(!is_possible(&at(&review, 1, [rejects])));
    assert!(!is_possible(&ends(1, 0, "t1p", false, TaskState::Error)));
}

#[test]
fn no_agent_starts_by_itself_after_a_run_that_only_brought_the_base_branch_in() {
    let after = |task: Task| Task {
        retries: will_be_retried().retries,
        ..task
    };
    let task = after(ends(1, 0, "t1p", false, TaskState::Failed));
    assert_eq!(task.planned_start(), None);
    assert!(!task.would_be_retried(crate::config::Failure::Check));
    assert_eq!(task.needs_from_person(), [Need::CheckFailed]);
    let other = Task {
        commit: Some("07he2".to_owned()),
        ..task
    };
    assert!(other.planned_start().is_some());
}

#[test]
fn only_an_agent_that_did_something_ends_what_nook_brought_in() {
    let task = ends(1, 0, "t1p", false, TaskState::Failed);
    let after = |ends: StateChanged| {
        let begins = changed(TaskState::Queued, TaskState::Running);
        at(&task, 1, [begins, Event::StateChanged(ends)])
    };
    let ran = after(change(TaskState::Running, TaskState::Verifying, "why"));
    assert!(!ran.has_base_as_commit());
    let back = after(StateChanged {
        back_from: Some(TaskState::Verifying),
        ..change(TaskState::Running, TaskState::Failed, "why")
    });
    assert!(back.has_base_as_commit());
}

#[test]
fn while_an_agent_works_on_it_a_task_holds_up_nobody() {
    let begins = changed(TaskState::Passed, TaskState::Running);
    let first = at(&checks_run(&in_turn(1)), 11, [begins]);
    assert_eq!(turns_at(minutes(11), &[first, behind(2)]), [None, NEXT]);
}

#[test]
fn nook_begins_again_only_once_before_a_push() {
    let once = passes(&behind(1), 0, "m1");
    assert!(once.may_get_newer_base());
    let twice = passes(&once, 1, "m2");
    assert!(!twice.may_get_newer_base());
    let pushed = says(&is_pushed(&twice, 2), Rules::Behind);
    assert!(!pushed.may_get_newer_base(), "there is nothing to push");
    assert!(passes(&pushed, 3, "m3").may_get_newer_base());

    let asked = gates(
        TaskState::Passed,
        update("m3", "t1p", true),
        "m3",
        TaskState::Passed,
    );
    assert!(at(&twice, 3, asked).may_get_newer_base());

    let review = ends(1, 0, "t1p", false, TaskState::NeedsReview);
    let approved = at(
        &review,
        1,
        [changed(TaskState::NeedsReview, TaskState::Passed)],
    );
    assert!(approved.has_base_to_push());
    assert!(!approved.may_get_newer_base(), "a person approved this one");
}

#[test]
fn after_three_rounds_without_a_merge_a_person_decides() {
    let round = |task: &Task, number: u64| {
        let task = passes(task, number * 20, &format!("m{number}"));
        says(&is_pushed(&task, number * 20 + 1), Rules::Behind)
    };
    let rounds = iter::successors(Some((behind(1), 1)), |(task, number)| {
        Some((round(task, *number), number + 1))
    });
    let rounds: Vec<Task> = rounds.map(|(task, _)| task).take(4).collect();
    for task in &rounds[..3] {
        assert_eq!(task.needs_from_person(), []);
        assert_eq!(turns_at(minutes(62), std::slice::from_ref(task)), [NEXT]);
    }
    let last = &rounds[3];
    assert_eq!(last.needs_from_person(), [Need::BaseMoves]);
    assert_eq!(
        turns_at(minutes(62), &[last.clone(), behind(2)]),
        [None, NEXT]
    );
    assert!(last.may_bring_base_in());
    let told = last.causes();
    assert_eq!(told.len(), 1);
    assert_eq!(
        told[0].describe(),
        "the base branch moved three times in a row before the merge, so merge the pull request \
         on GitHub now if you may, update it again, or turn on a merge queue there"
    );
    // While its checks run, it can still be merged.
    assert_eq!(checks_run(last).needs_from_person(), []);

    let asked = gates(
        TaskState::Passed,
        update("m9", "t1p", true),
        "m9",
        TaskState::Passed,
    );
    let asked = says(&is_pushed(&at(last, 80, asked), 81), Rules::Behind);
    assert_eq!(asked.needs_from_person(), [], "a person began anew");

    // What somebody else pushed for it is no round.
    let other = at(&rounds[2], 70, [pushed("07he2")]);
    let other = Task {
        commit: Some("07he2".to_owned()),
        ..other
    };
    assert_eq!(says(&other, Rules::Behind).needs_from_person(), []);
}

#[test]
fn the_settings_can_leave_the_base_branch_to_a_person() {
    let off = BaseRow {
        nook_brings_it_in: false,
        ..row(now())
    };
    let tasks = [behind(1), behind(2), task(3, Rules::Met, false)];
    let turns = tasks
        .iter()
        .map(|it| super::super::base_turn(it, &tasks, off));
    let by_person = Some(BaseTurn::ByPerson);
    assert_eq!(turns.collect::<Vec<_>>(), [by_person, by_person, None]);
    assert!(behind(1).may_bring_base_in());
}
