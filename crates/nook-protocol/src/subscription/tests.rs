use std::num::NonZeroUsize;
use std::time::UNIX_EPOCH;

use super::{LiveTasks, Slots};
use crate::event::PullRequest;
use crate::hold::Hold;
use crate::protocol::samples::issue::sample_issue;
use crate::protocol::{Response, Snapshot, TaskNotClosed, TaskNotMerged, TeardownLeft};
use crate::pull_request::event::samples::sample_pull_request;
use crate::queue::Turn;
use crate::stop::{Stop, StoppedBy};
use crate::task::{NotClosed, Task, TaskId, TaskState, samples};

/// The daemon says that this is over only with its next round.
#[test]
fn a_task_that_went_on_is_not_one_that_cannot_be_closed() {
    let mut live = LiveTasks::default();
    let task = |state_event| Task {
        state_event,
        ..samples::task(TaskState::Passed)
    };
    let why = "a lock".to_owned();
    let not_closed = TaskNotClosed {
        task: task(7).id,
        state_event: 7,
        why: Some(why.clone()),
        by_merge: false,
    };
    let tasks = vec![not_closed];
    live.apply(Response::TasksNotClosed { tasks });
    let mut told = |task: Task| {
        let tasks = vec![task];
        live.apply(Response::Snapshot(Snapshot { seq: 1, tasks }));
        live.tasks().next().unwrap().not_closed.clone()
    };
    assert_eq!(told(task(7)), Some(NotClosed::Fails(why)));
    assert_eq!(told(task(8)), None);
}

#[test]
fn a_task_with_another_commit_is_not_one_that_could_not_be_merged() {
    let mut live = LiveTasks::default();
    let task = |commit: &str| {
        let pull_request = PullRequest {
            commit: commit.to_owned(),
            ..sample_pull_request()
        };
        Task {
            pull_request: Some(pull_request),
            ..samples::task(TaskState::Passed)
        }
    };
    let not_merged = TaskNotMerged {
        task: task("c1").id,
        commit: "c1".to_owned(),
        why: "no answer".to_owned(),
    };
    let tasks = vec![not_merged];
    live.apply(Response::TasksNotMerged { tasks });
    let mut told = |task: Task| {
        let tasks = vec![task];
        live.apply(Response::Snapshot(Snapshot { seq: 1, tasks }));
        live.tasks().next().unwrap().not_merged.clone()
    };
    assert_eq!(told(task("c1")).as_deref(), Some("no answer"));
    assert_eq!(told(task("c2")), None);
}

#[test]
fn a_queued_task_has_what_holds_back_all_of_them_as_the_daemon_said_last() {
    let pending = |id, state, talks| Task {
        id: TaskId::new(id).unwrap(),
        talks,
        ..samples::task(state)
    };
    let mut live = LiveTasks::default();
    live.apply(Response::Snapshot(Snapshot {
        seq: 1,
        tasks: vec![
            pending(1, TaskState::Queued, false),
            pending(2, TaskState::Waiting, false),
            pending(3, TaskState::Queued, true),
        ],
    }));
    let mut holds = |message| {
        live.apply(message);
        let holds = live.tasks().map(|task| task.queue_hold.as_deref().cloned());
        let [first, waits, talks] = holds.collect::<Vec<_>>().try_into().unwrap();
        assert_eq!((waits, talks), (None, None));
        first
    };
    let slots = |max_parallel, used| {
        Response::Slots(Slots {
            max_parallel: NonZeroUsize::new(max_parallel),
            used,
        })
    };
    let full = Hold::Slots {
        limit: NonZeroUsize::new(2).unwrap(),
    };
    let stop = Stop {
        by: StoppedBy::User,
        reason: None,
        at: UNIX_EPOCH,
    };

    assert_eq!(holds(Response::Pong), None);
    assert_eq!(holds(slots(2, 1)), None);
    assert_eq!(holds(slots(2, 2)), Some(full.clone()));
    // The limit can be lowered while they run.
    assert_eq!(holds(slots(2, 3)), Some(full.clone()));
    let stopped = Response::ProjectStop { stop: Some(stop) };
    assert_eq!(holds(stopped), Some(Hold::Stopped));
    assert_eq!(holds(Response::ProjectStop { stop: None }), Some(full));
    // The settings cannot be read, so nobody knows how many there are.
    assert_eq!(holds(slots(0, 3)), None);
}

#[test]
fn only_a_queued_task_without_a_conversation_waits_for_its_teardown_and_says_so() {
    let pending = |id, state, talks| Task {
        id: TaskId::new(id).unwrap(),
        talks,
        turn: Some(Box::new(Turn::new(UNIX_EPOCH))),
        ..samples::task(state)
    };
    let mut live = LiveTasks::default();
    live.apply(Response::Snapshot(Snapshot {
        seq: 1,
        tasks: vec![
            pending(1, TaskState::Queued, false),
            pending(2, TaskState::Waiting, false),
            pending(3, TaskState::Queued, true),
            pending(4, TaskState::Queued, false),
        ],
    }));
    let mut holds = |tasks: &[u64]| {
        let left = |&id: &u64| TeardownLeft {
            task: TaskId::new(id).unwrap(),
            group: 4242,
        };
        let tasks = tasks.iter().map(left).collect();
        live.apply(Response::TeardownsLeft { tasks });
        let holds = live.tasks().map(|task| task.turn.as_ref()?.own_hold());
        holds.collect::<Vec<_>>()
    };
    let hold = Some(Hold::Teardown { group: 4242 });
    assert_eq!(holds(&[1, 2, 3]), [hold, None, None, None]);
    assert_eq!(holds(&[]), [None, None, None, None]);
}

#[test]
fn the_task_of_an_issue_is_the_last_one_that_is_open() {
    let of_issue = |id, state| Task {
        id: TaskId::new(id).unwrap(),
        issue: Some(sample_issue()),
        ..samples::task(state)
    };
    let mut live = LiveTasks::default();
    live.apply(Response::Snapshot(Snapshot {
        seq: 1,
        tasks: vec![
            of_issue(1, TaskState::Failed),
            of_issue(2, TaskState::Running),
            of_issue(3, TaskState::Merged),
            Task {
                issue: None,
                ..of_issue(4, TaskState::Running)
            },
        ],
    }));
    let found = live.open_task_of(&sample_issue()).map(|task| task.id);
    assert_eq!(found, TaskId::new(2));
}
