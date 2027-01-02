//! The rules are in `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`.

use std::time::{Duration, SystemTime};

use super::{BaseRow, BaseTurn, UpToDate};
use crate::config::event::samples::sample_config;
use crate::earlier::Earlier;
use crate::earlier::event::samples::sample_built_on;
use crate::event::samples::{change, created, recorded};
use crate::event::{ConfigRecorded, Event, HoldBy, MergeHeld, PushFailed, Update};
use crate::pull_request::event::samples::{
    sample_pull_request, sample_push_failed, sample_status, sample_unreachable,
};
use crate::pull_request::{
    MergeQueue, Mergeability, PullRequestCheck, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus, Review, ReviewVerdict, Rules,
};
use crate::task::{Need, Task, TaskId, TaskState};

const COMMIT: &str = "c0ffee";

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

fn with(task: &Task, events: impl IntoIterator<Item = Event>) -> Task {
    let events = recorded(events);
    { events.iter() }
        .fold(Some(task.clone()), Task::after)
        .unwrap()
}

fn check(outcome: PullRequestCheckOutcome) -> PullRequestCheck {
    PullRequestCheck {
        name: "test".to_owned(),
        outcome,
        url: None,
        job: Some(1),
        proves_nothing: false,
        log: None,
    }
}

fn status(rules: Rules) -> PullRequestStatus {
    PullRequestStatus {
        state: PullRequestState::Open,
        commit: COMMIT.to_owned(),
        base: "main".into(),
        mergeability: Mergeability::Clean,
        checks: vec![check(PullRequestCheckOutcome::Passed)],
        reviews: Vec::new(),
        comments: Vec::new(),
        is_draft: false,
        rules,
        has_open_suite: false,
        is_before_base_moved: false,
        if_nook_merges: None,
        merge_queue: MergeQueue::NoQueue,
        ..sample_status()
    }
}

/// A Passed task with an open pull request. Nook merges it if `auto_merge` says so.
fn task(number: u64, rules: Rules, auto_merge: bool) -> Task {
    let config = ConfigRecorded {
        auto_merge,
        auto_pull_request: true,
        ..sample_config()
    };
    let events = [
        Event::TaskCreated(created("nook/1")),
        Event::ConfigRecorded(config),
    ];
    let events = recorded(events);
    let task = { events.iter() }.fold(None, Task::after).unwrap();
    Task {
        id: id(number),
        state: TaskState::Passed,
        commit: Some(COMMIT.to_owned()),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(status(rules)),
        ..task
    }
}

fn behind(number: u64) -> Task {
    task(number, Rules::Behind, false)
}

fn told(task: Task, change: impl FnOnce(&mut PullRequestStatus)) -> Task {
    let mut task = task;
    change(task.pull_request_status.as_mut().unwrap());
    task
}

fn held(task: &Task) -> Task {
    let held = MergeHeld {
        held: true,
        by: HoldBy::Person,
        what: None,
    };
    with(task, [Event::MergeHeld(held)])
}

fn prepared(merged: &str, for_pull_request: bool) -> Event {
    Event::UpdatePrepared(Box::new(Update {
        commit: COMMIT.to_owned(),
        built_on: sample_built_on(),
        merged: merged.to_owned(),
        base: Some("main".into()),
        for_pull_request,
        by_person: false,
    }))
}

/// The time of the first event of each list of them.
fn now() -> SystemTime {
    recorded([prepared(COMMIT, true)])[0].recorded_at
}

fn row(now: SystemTime) -> BaseRow {
    BaseRow {
        project_is_stopped: false,
        nook_brings_it_in: true,
        now,
    }
}

/// Nook merged the base branch, and this is the state of the run.
fn getting(task: &Task, state: TaskState) -> Task {
    Task {
        state,
        ..with(task, [prepared(COMMIT, true)])
    }
}

fn turns(tasks: &[Task]) -> Vec<Option<BaseTurn>> {
    turns_at(now(), tasks)
}

fn turns_at(now: SystemTime, tasks: &[Task]) -> Vec<Option<BaseTurn>> {
    let turn = |task| super::base_turn(task, tasks, row(now));
    tasks.iter().map(turn).collect()
}

const NEXT: Option<BaseTurn> = Some(BaseTurn::Next);

fn after(task: u64) -> BaseTurn {
    BaseTurn::After {
        task: id(task),
        since: None,
    }
}

fn after_turn(task: u64, since: SystemTime) -> BaseTurn {
    BaseTurn::After {
        task: id(task),
        since: Some(since),
    }
}

#[test]
fn nook_brings_the_base_branch_in_only_if_nothing_else_is_missing() {
    assert_eq!(turns(&[behind(1)]), [NEXT]);
    assert_eq!(turns(&[task(1, Rules::Behind, true)]), [NEXT]);
    let base = { behind(1).pull_request_status }.and_then(|status| status.base_commit);
    let earlier = Earlier {
        task: id(7),
        had: base.clone(),
        now: base,
        closed: None,
    };
    let review = Review {
        id: "R1".to_owned(),
        author: "mika".to_owned(),
        verdict: ReviewVerdict::ChangesRequested,
        is_answered: false,
    };
    let runs = check(PullRequestCheckOutcome::Running);
    let failed = check(PullRequestCheckOutcome::Failed);
    let cases = vec![
        (
            "the rules are met",
            told(behind(1), |it| it.rules = Rules::Met),
        ),
        (
            "it needs an approval",
            told(behind(1), |it| it.rules = Rules::NeedsApproval),
        ),
        (
            "a rule blocks it",
            told(behind(1), |it| it.rules = Rules::Blocked),
        ),
        ("it is a draft", told(behind(1), |it| it.is_draft = true)),
        ("a check runs", told(behind(1), |it| it.checks = vec![runs])),
        (
            "a check failed",
            told(behind(1), |it| it.checks = vec![failed]),
        ),
        (
            "somebody requested changes",
            told(behind(1), |it| it.reviews = vec![review]),
        ),
        (
            "there is a merge queue",
            told(behind(1), |it| it.merge_queue = MergeQueue::NotQueued),
        ),
        (
            "GitHub has not decided since the base branch moved",
            told(behind(1), |it| it.is_before_base_moved = true),
        ),
        (
            "it has commits of somebody else",
            told(behind(1), |it| it.commit = "07he2".to_owned()),
        ),
        (
            "it is closed",
            told(behind(1), |it| it.state = PullRequestState::Closed),
        ),
        (
            "GitHub does not answer",
            Task {
                pull_request_unreachable: Some(sample_unreachable()),
                ..behind(1)
            },
        ),
        (
            "the last commit is not pushed",
            Task {
                commit: Some("n3w".to_owned()),
                ..behind(1)
            },
        ),
        (
            "an earlier task is not merged",
            Task {
                earlier: vec![earlier],
                ..behind(1)
            },
        ),
        (
            "it did not pass",
            Task {
                state: TaskState::NeedsReview,
                ..behind(1)
            },
        ),
    ];
    for (case, task) in cases {
        assert_eq!(turns(std::slice::from_ref(&task)), [None], "{case}");
        assert!(!task.may_bring_base_in(), "{case}");
    }
    let stopped = BaseRow {
        project_is_stopped: true,
        ..row(now())
    };
    assert_eq!(super::base_turn(&behind(1), &[behind(1)], stopped), None);
}

#[test]
fn one_task_at_a_time_gets_the_base_branch() {
    assert_eq!(
        turns(&[behind(1), behind(2), behind(3)]),
        [NEXT, Some(after(1)), Some(after(1))]
    );
    let other = told(behind(2), |it| it.base = "release".into());
    assert_eq!(turns(&[behind(1), other]), [NEXT, NEXT], "other branches");
}

#[test]
fn the_next_one_waits_until_the_first_is_merged_or_needs_a_person() {
    let first = behind(2);
    let not_pushed = Task {
        pull_request: Some(crate::event::PullRequest {
            commit: "01d".to_owned(),
            ..sample_pull_request()
        }),
        ..getting(&first, TaskState::Passed)
    };
    let just_pushed = Task {
        pull_request_status: None,
        ..getting(&first, TaskState::Passed)
    };
    let passed = getting(&first, TaskState::Passed);
    let is_under_way = [
        ("its gates run", getting(&first, TaskState::Verifying)),
        ("it is not pushed", not_pushed),
        ("it was just pushed", just_pushed),
        (
            "its checks run",
            told(passed.clone(), |it| {
                it.checks = vec![check(PullRequestCheckOutcome::Running)];
            }),
        ),
        (
            "GitHub has not decided",
            told(passed.clone(), |it| it.rules = Rules::Unknown),
        ),
        (
            "it can be merged",
            told(passed.clone(), |it| it.rules = Rules::Met),
        ),
        ("the base branch moved again", passed.clone()),
    ];
    for (case, first) in is_under_way {
        let turn = Some(after_turn(2, now()));
        assert_eq!(turns(&[behind(1), first])[0], turn, "{case}");
    }

    let gives_way = [
        ("a gate failed", getting(&first, TaskState::Failed)),
        ("it needs review", getting(&first, TaskState::NeedsReview)),
        (
            "a check on GitHub failed",
            told(passed.clone(), |it| {
                it.checks = vec![check(PullRequestCheckOutcome::Failed)];
            }),
        ),
        (
            "it needs an approval again",
            told(passed.clone(), |it| it.rules = Rules::NeedsApproval),
        ),
        (
            "a person holds its merge",
            held(&told(task(2, Rules::Met, true), |_| {})),
        ),
        (
            "it was merged",
            Task {
                state: TaskState::Merged,
                ..passed
            },
        ),
    ];
    for (case, first) in gives_way {
        assert_eq!(turns(&[behind(1), first])[0], NEXT, "{case}");
    }
}

#[test]
fn what_nook_merges_by_itself_does_not_wait_for_a_person() {
    let by_nook = task(2, Rules::Behind, true);
    assert_eq!(turns(&[behind(1), by_nook.clone()]), [Some(after(2)), NEXT]);
    let ready = task(1, Rules::Met, false);
    assert_eq!(turns(&[ready, by_nook.clone()]), [None, NEXT]);
    // A person merges this one, and the other one waits for that.
    let ready = task(1, Rules::Met, false);
    assert_eq!(turns(&[ready, behind(2)]), [None, Some(after(1))]);

    let held = held(&task(1, Rules::Behind, true));
    assert_eq!(turns(std::slice::from_ref(&held)), [NEXT]);
    assert_eq!(turns(&[held.clone(), by_nook]), [Some(after(2)), NEXT]);
    assert_eq!(turns(&[held, behind(2)]), [Some(after(2)), NEXT]);
}

#[test]
fn a_failure_needs_a_person_who_can_have_it_tried_again() {
    let failed = PushFailed {
        in_update: true,
        base: Some("main".into()),
        ..sample_push_failed()
    };
    let task = with(&behind(1), [Event::PushFailed(failed)]);
    assert_eq!(task.needs_from_person(), [Need::BaseFailed]);
    assert_eq!(turns(&[task.clone(), behind(2)]), [None, NEXT]);
    assert!(task.may_bring_base_in());
    assert!(!task.needs_update(), "that is about earlier tasks");

    // GitHub sees it too, and a fix helps.
    let conflict = told(task, |it| {
        it.mergeability = sample_conflict_there();
    });
    let needs = conflict.needs_from_person();
    assert!(matches!(needs[..], [Need::PullRequest(_)]), "{needs:?}");
}

fn sample_conflict_there() -> Mergeability {
    Mergeability::Conflict(crate::pull_request::Conflict {
        base_commit: "ba5e2".to_owned(),
        files: None,
    })
}

#[test]
fn a_person_sees_how_often_the_base_branch_was_brought_in() {
    let first = behind(1);
    let said = |task: &Task| {
        let tasks = [task.clone()];
        task.up_to_date(&tasks, row(now()))
            .map(|it| it.describe(now()))
    };
    assert_eq!(said(&first).as_deref(), Some("nook brings main in next"));
    assert_eq!(said(&task(1, Rules::Met, false)), None);

    let once = with(&first, [prepared("m1", true)]);
    let twice = with(&once, [prepared("m2", true)]);
    let times = |task: &Task| {
        let brought_in = task.at_base.brought_in.as_ref();
        brought_in.map(|it| it.times)
    };
    assert_eq!((times(&once), times(&twice)), (Some(1), Some(2)));
    let met = told(twice.clone(), |it| it.rules = Rules::Met);
    let says = "nook brought main in 2 times, the turn of this task began 0s ago";
    assert_eq!(said(&met).as_deref(), Some(says));
    let blocked = told(twice, |it| it.rules = Rules::Blocked);
    assert_eq!(
        said(&blocked).as_deref(),
        Some("nook brought main in 2 times")
    );

    // What a run of the agent takes in before its gates is something else.
    assert_eq!(times(&with(&first, [prepared("m1", false)])), None);

    let waits = |turn| {
        let waits = UpToDate {
            base: "main".into(),
            times: 1,
            turn: Some(turn),
        };
        waits.describe(now() + Duration::from_mins(12))
    };
    let broken = BaseTurn::Broken { task: id(4) };
    assert_eq!(
        [
            waits(after(4)),
            waits(after_turn(4, now())),
            waits(broken),
            waits(BaseTurn::ByPerson)
        ],
        [
            "nook brought main in 1 time, nook brings main in after task 4",
            "nook brought main in 1 time, nook brings main in after task 4, whose turn began 12m \
             ago",
            "nook brought main in 1 time, a gate of task 4 did not pass with the last changes of \
             main, so nook waits until main moves or you update one of the tasks",
            "nook brought main in 1 time, GitHub wants it up to date with main, and \
             `take_in_base = false` leaves that to you: `U` or `nook task update` does it",
        ]
    );
}

/// The settings about a first push say nothing about this one.
#[test]
fn nook_pushes_the_merge_that_it_made_for_the_pull_request() {
    let old = crate::event::PullRequest {
        commit: "01d".to_owned(),
        ..sample_pull_request()
    };
    let passed = Task {
        pull_request: Some(old),
        ..getting(&behind(1), TaskState::Passed)
    };
    assert!(passed.has_base_to_push());
    let more = Task {
        commit: Some("m0re".to_owned()),
        ..passed.clone()
    };
    assert!(!more.has_base_to_push(), "another commit");
    for state in [TaskState::NeedsReview, TaskState::Failed] {
        let task = Task {
            state,
            ..passed.clone()
        };
        assert!(!task.has_base_to_push(), "{state}");
    }
    let closed = told(passed, |it| it.state = PullRequestState::Closed);
    assert!(!closed.has_base_to_push());
}

mod turns;
