use crate::event::{Event, StateChanged, WorktreeCreated};
use crate::store::fixture::{created, recorded};
use crate::task::history::History;
use crate::task::samples::task;
use crate::task::{Task, TaskState, Worktrees};
use crate::transition::Trigger;

#[test]
fn a_task_and_its_history_say_the_same_about_its_worktree() {
    let step = |from, trigger| {
        Event::StateChanged(StateChanged::new(from, trigger, "why".to_owned()).unwrap())
    };
    let made = || {
        Event::WorktreeCreated(WorktreeCreated {
            base_commit: "ba5e".to_owned(),
            contains: Vec::new(),
            from_github: None,
        })
    };
    let events = [
        (Event::TaskCreated(created("nook/1")), None, None),
        (made(), Some(1), Some(1)),
        (
            step(TaskState::Preparing, Trigger::PreparationFailed),
            Some(1),
            Some(1),
        ),
        (step(TaskState::Error, Trigger::Drop), None, Some(1)),
        (step(TaskState::Dropped, Trigger::Retry), None, Some(1)),
        (made(), Some(2), Some(2)),
    ];
    let mut task = None;
    let mut so_far = Vec::new();
    for (event, current, last) in events {
        so_far.push(event);
        let recorded = recorded(so_far.clone());
        task = Task::after(task, recorded.last().unwrap());
        let worktrees = task.as_ref().unwrap().worktrees;
        assert_eq!((worktrees.current(), worktrees.last()), (current, last));
        let history = History::read(recorded);
        assert_eq!(history.has_recorded_worktree(), current.is_some());
        assert_eq!(history.base_commit.is_some(), last.is_some());
    }
}

#[test]
fn a_task_that_is_dropped_before_it_has_a_worktree_has_had_none() {
    let mut worktrees = Worktrees::default();
    worktrees.note_dropped();
    assert_eq!(worktrees, Worktrees::default());
}

#[test]
fn an_event_that_cannot_be_read_still_says_that_a_worktree_was_made() {
    let before = task(TaskState::Running);
    let mut after = before.clone();
    assert!(!after.miss("future_thing", "why".to_owned()));
    assert_eq!(after, before);
    assert!(!after.miss("worktree_created", "why".to_owned()));
    assert_eq!(after.worktrees.current(), Some(1));
    assert_eq!(after.state, TaskState::Running);
    assert!(after.miss("state_changed", "why".to_owned()));
    assert_eq!(after.state, TaskState::Error);
}
