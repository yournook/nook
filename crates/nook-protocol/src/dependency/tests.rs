use strum::VariantArray as _;

use super::{
    Blocker, BlockerStatus, Holder, circle, describe, describe_stuck, holders, to_wait_for,
};
use crate::issue::known::IssueRef;
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};

fn ids<const N: usize>(ids: [u64; N]) -> Vec<TaskId> {
    ids.map(|id| TaskId::new(id).unwrap()).to_vec()
}

#[test]
fn a_task_is_held_back_by_all_that_neither_passed_nor_was_merged() {
    for &state in TaskState::VARIANTS {
        let is_held = holders(&ids([1]), |_| Some(state)).count() == 1;
        let is_done = matches!(state, TaskState::Passed | TaskState::Merged);
        assert_eq!(is_held, !is_done, "{state}");
    }
}

#[test]
fn what_holds_a_task_back_is_named_with_its_state() {
    let states = |id: TaskId| match id.get() {
        1 => Some(TaskState::Passed),
        2 => Some(TaskState::NeedsReview),
        3 => Some(TaskState::Cleaned),
        _ => None,
    };
    let holders: Vec<_> = holders(&ids([1, 2, 3, 4]), states).collect();
    assert_eq!(
        describe(&holders, &[]),
        "waits for task 2 (needs review), task 3 (cleaned, so it never passes), task 4 (error)"
    );
}

#[test]
fn what_github_says_is_named_with_the_issue_and_what_is_done_is_not() {
    let blocker = |repository: Option<&str>, number, status| Blocker {
        issue: IssueRef {
            repository: repository.map(str::to_owned),
            number,
        },
        status,
    };
    let task = |id| TaskId::new(id).unwrap();
    let why = "GitHub does not show it".to_owned();
    let blocked_by = [
        blocker(None, 4, BlockerStatus::Task { task: task(2) }),
        blocker(None, 5, BlockerStatus::Open),
        blocker(None, 6, BlockerStatus::Completed { base_commit: None }),
        blocker(None, 7, BlockerStatus::NotPlanned),
        blocker(Some("a/b"), 8, BlockerStatus::Unreadable { why }),
    ];
    let running = |id| Holder {
        task: task(id),
        state: TaskState::Running,
    };
    assert_eq!(
        describe(&[running(1), running(2)], &blocked_by),
        "waits for task 1 (running), task 2 (running, #4 on GitHub), #5 (open), \
         #7 (closed as not planned), a/b#8 (GitHub does not show it)"
    );
}

#[test]
fn an_error_from_github_cannot_change_what_the_terminal_shows() {
    let blocked_by = [Blocker {
        issue: IssueRef {
            repository: None,
            number: 8,
        },
        status: BlockerStatus::Unreadable {
            why: "gone\u{1b}[2J\nfor good".to_owned(),
        },
    }];
    let expected = r"waits for #8 (gone\u{1b}[2J for good)";
    assert_eq!(describe(&[], &blocked_by), expected);
    assert_eq!(describe_stuck(&[], &blocked_by, &[]), expected);
}

#[test]
fn a_task_from_a_label_follows_the_blockers_until_its_first_run() {
    let open = Blocker {
        issue: IssueRef {
            repository: None,
            number: 4,
        },
        status: BlockerStatus::Open,
    };
    for (state, runs, is_blocked, follows) in [
        (TaskState::Queued, 1, false, true),
        (TaskState::Running, 1, false, false),
        (TaskState::Queued, 2, false, false),
        (TaskState::Waiting, 2, true, true),
        (TaskState::Running, 2, true, false),
    ] {
        let by_label = Task {
            runs,
            by_label: true,
            blocked_by: { is_blocked.then(|| open.clone()) }.into_iter().collect(),
            ..task(state)
        };
        assert_eq!(by_label.follows_blockers(), follows, "{state}, run {runs}");
        let by_a_person = Task {
            by_label: false,
            ..by_label
        };
        assert!(!by_a_person.follows_blockers());
    }
}

#[test]
fn a_task_that_was_given_up_is_named_once() {
    let holder = |id, state| Holder {
        task: TaskId::new(id).unwrap(),
        state,
    };
    let dropped = holder(1, TaskState::Dropped);
    let waiting = holder(2, TaskState::Waiting);
    assert_eq!(
        describe_stuck(&[dropped], &[], &[dropped]),
        "waits for task 1 (dropped)"
    );
    assert_eq!(
        describe_stuck(&[waiting], &[], &[dropped]),
        "waits for task 2 (waiting), stuck behind task 1 (dropped)"
    );
}

#[test]
fn a_circle_is_found_with_the_tasks_in_it() {
    // 2 needs 1, 3 needs 2, 4 needs 1 and 3, and 5 needs nothing.
    let needs = [ids([]), ids([1]), ids([2]), ids([1, 3]), ids([])];
    let found = |id, after: &[TaskId]| {
        let needs_of = |task: TaskId| {
            let at = usize::try_from(task.get()).unwrap() - 1;
            needs.get(at).cloned().unwrap_or_default()
        };
        circle(TaskId::new(id).unwrap(), after, needs_of)
    };
    assert_eq!(found(6, &ids([6])), Some(ids([6])));
    assert_eq!(found(6, &ids([1, 3, 4, 5])), None);
    assert_eq!(found(1, &ids([5, 3])), Some(ids([1, 3, 2])));
    assert_eq!(found(5, &ids([4])), None);
}

#[test]
fn a_task_can_wait_for_any_other_that_is_open_and_for_a_closed_one_only_if_it_does_already() {
    let numbered = |id, state| Task {
        id: TaskId::new(id).unwrap(),
        ..task(state)
    };
    let tasks = [
        numbered(1, TaskState::Passed),
        numbered(2, TaskState::Dropped),
        numbered(3, TaskState::Merged),
        numbered(4, TaskState::Waiting),
    ];
    let offered = |id: Option<u64>, already: Vec<TaskId>| {
        let id = id.and_then(TaskId::new);
        let offered = to_wait_for(tasks.iter(), id, |id| already.contains(&id));
        offered.map(|task| task.id).collect::<Vec<_>>()
    };
    assert_eq!(offered(None, ids([])), ids([1, 4]));
    assert_eq!(offered(Some(4), ids([])), ids([1]));
    assert_eq!(offered(Some(4), ids([2])), ids([1, 2]));
}
