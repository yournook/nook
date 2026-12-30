use std::time::SystemTime;

use strum::VariantArray as _;

use super::{Board, Group};
use crate::activity::Activity;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{Mergeability, PullRequestState, PullRequestStatus};
use crate::queue::Turn;
use crate::retry::auto::samples::will_be_retried;
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};

fn numbered(id: u64, state: TaskState) -> Task {
    Task {
        id: TaskId::new(id).unwrap(),
        ..task(state)
    }
}

/// `task` with a pull request that is in `state` and has no other problem.
fn with_pull_request(task: Task, state: PullRequestState) -> Task {
    let status = PullRequestStatus {
        state,
        mergeability: Mergeability::Clean,
        checks: Vec::new(),
        reviews: Vec::new(),
        ..sample_status()
    };
    Task {
        commit: Some(status.commit.clone()),
        pull_request: Some(sample_pull_request()),
        pull_request_status: Some(status),
        ..task
    }
}

fn whose_agent_waits(task: Task) -> Task {
    Task {
        activity: Some(Activity {
            last_output: Some(SystemTime::UNIX_EPOCH),
            last_operation: None,
            waits_for_user: true,
        }),
        ..task
    }
}

fn board(tasks: impl IntoIterator<Item = Task>) -> Board<u64> {
    let tasks: Vec<Task> = tasks.into_iter().collect();
    Board::of(tasks.iter().map(|task| (0, task.id.get(), task)))
}

#[test]
fn the_state_of_a_task_puts_it_into_a_group() {
    for &state in TaskState::VARIANTS {
        let group = match state {
            TaskState::Waiting | TaskState::Queued => Some(Group::Queued),
            TaskState::Preparing | TaskState::Running | TaskState::Verifying => {
                Some(Group::Working)
            }
            TaskState::NeedsReview | TaskState::Failed | TaskState::Error => Some(Group::NeedsYou),
            TaskState::Passed => Some(Group::Ready),
            TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => None,
        };
        assert_eq!(task(state).group(), group, "{state}");
    }
}

#[test]
fn what_needs_a_person_or_goes_on_by_itself_comes_before_the_state() {
    let passed = |state| with_pull_request(task(TaskState::Passed), state);
    let merged = with_pull_request(task(TaskState::Merged), PullRequestState::Merged);
    for (task, group) in [
        (passed(PullRequestState::Open), Some(Group::Ready)),
        (passed(PullRequestState::Closed), Some(Group::NeedsYou)),
        (
            whose_agent_waits(task(TaskState::Running)),
            Some(Group::NeedsYou),
        ),
        (will_be_retried(), Some(Group::Queued)),
        (merged, None),
    ] {
        assert_eq!(task.group(), group, "{task:?}");
    }
}

#[test]
fn decisions_come_before_what_failed_and_that_before_what_went_wrong() {
    let closed = with_pull_request(numbered(4, TaskState::Passed), PullRequestState::Closed);
    let board = board(vec![
        numbered(1, TaskState::Failed),
        numbered(2, TaskState::Error),
        numbered(3, TaskState::NeedsReview),
        closed,
        numbered(5, TaskState::Passed),
        numbered(6, TaskState::Passed),
        numbered(7, TaskState::Failed),
        whose_agent_waits(numbered(8, TaskState::Running)),
        numbered(9, TaskState::Merged),
        numbered(10, TaskState::Running),
    ]);
    assert_eq!(board.column(Group::NeedsYou), [8, 4, 3, 7, 1, 2]);
    assert_eq!(board.column(Group::Ready), [6, 5]);
    assert_eq!((board.closed, board.running), (1, 2));
    assert_eq!(board.in_list_order(), [8, 4, 3, 7, 1, 2, 10, 6, 5]);
}

#[test]
fn what_is_queued_is_in_the_order_in_which_it_starts() {
    let at = |id, place| {
        let task = numbered(id, TaskState::Queued);
        let turn = Turn {
            since: task.state_since,
            place,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: Vec::new(),
        };
        Task {
            turn: Some(Box::new(turn)),
            ..task
        }
    };
    let board = board(vec![
        at(1, None),
        at(2, Some(2)),
        at(3, Some(1)),
        at(4, None),
    ]);
    assert_eq!(board.column(Group::Queued), [3, 2, 1, 4]);
}

#[test]
fn the_tasks_of_each_project_are_together() {
    let tasks = [1, 2].map(|id| numbered(id, TaskState::Running));
    let of = |project: usize| {
        { tasks.iter() }.map(move |task| (project, (project, task.id.get()), task))
    };
    let board = Board::of(of(1).chain(of(0)));
    let working = board.column(Group::Working);
    assert_eq!(working, [(0, 2), (0, 1), (1, 2), (1, 1)]);
}

#[test]
fn a_place_that_is_gone_is_the_nearest_one_that_there_is() {
    let tasks = vec![
        numbered(1, TaskState::Passed),
        numbered(2, TaskState::Passed),
        numbered(3, TaskState::NeedsReview),
    ];
    let some = board(tasks);
    assert_eq!(some.first(), Some(3));
    assert_eq!(some.position(1), Some((Group::Ready, 1)));
    for (from, to) in [
        ((Group::Ready, 5), (Group::Ready, 1)),
        ((Group::NeedsYou, 0), (Group::NeedsYou, 0)),
        // The next group of the list is as near as the one before, and comes first.
        ((Group::Queued, 0), (Group::Ready, 0)),
        ((Group::Working, 1), (Group::NeedsYou, 0)),
    ] {
        assert_eq!(some.near(from), Some(to), "{from:?}");
    }
    assert_eq!(board(Vec::new()).near((Group::Ready, 0)), None);
}
