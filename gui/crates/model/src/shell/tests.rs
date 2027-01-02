use std::sync::Arc;

use nook_protocol::open_terminal::{OpenTerminals, agent_works_too};
use nook_protocol::protocol::{Response, Snapshot as Tasks};
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::samples::task;
use nook_protocol::task::{TaskId, TaskState};

use crate::lead::tests::snapshot;
use crate::snapshot::{Link, ProjectView, Snapshot};

/// With a task in the first project, and the terminals of both.
fn with_task(state: TaskState) -> Snapshot {
    let mut live = LiveTasks::default();
    let tasks = vec![task(state)];
    live.apply(Response::Snapshot(Tasks { seq: 1, tasks }));
    live.apply(Response::OpenTerminals(OpenTerminals {
        clone: true,
        tasks: Vec::new(),
    }));
    let mut snapshot = snapshot();
    snapshot.projects[0].live = Some(Arc::new(live));
    snapshot.projects[0].knows_terminals = true;
    snapshot
}

#[test]
fn a_project_says_whether_the_terminal_in_its_clone_is_open() {
    let snapshot = with_task(TaskState::NeedsReview);
    let open = snapshot.projects.iter().map(ProjectView::has_terminal);
    assert_eq!(open.collect::<Vec<_>>(), [true, false]);
}

#[test]
fn a_terminal_whose_task_or_project_is_gone_says_why_it_is_closed() {
    let mut snapshot = with_task(TaskState::NeedsReview);
    let project = snapshot.projects[0].key.clone();
    let id = |id| TaskId::new(id).unwrap();
    let (here, gone) = (
        project.task(id(1)).terminal(),
        project.task(id(9)).terminal(),
    );
    let clone = project.terminal();
    let why = |snapshot: &Snapshot, of| snapshot.terminal_is_gone(of, "The app");
    for of in [&here.of, &clone.of] {
        assert_eq!(why(&snapshot, of), None);
    }
    let said = why(&snapshot, &gone.of);
    assert_eq!(
        said.as_deref(),
        Some("Task 9 is gone, and so its terminal is closed.")
    );

    snapshot.projects.clear();
    let said = why(&snapshot, &here.of);
    assert_eq!(
        said.as_deref(),
        Some("The project The app is gone, and so its terminal is closed.")
    );
    snapshot.link = Link::Connecting;
    assert_eq!(why(&snapshot, &here.of), None, "nobody knows");
}

#[test]
fn a_person_hears_that_the_agent_works_in_the_same_worktree_only_if_it_does() {
    let note = |state| {
        let snapshot = with_task(state);
        let project = &snapshot.projects[0].key;
        let task = project.task(TaskId::new(1).unwrap()).terminal();
        assert_eq!(snapshot.note_about_terminal(&project.terminal().of), None);
        snapshot.note_about_terminal(&task.of)
    };
    assert_eq!(note(TaskState::Running), Some(agent_works_too()));
    assert_eq!(note(TaskState::NeedsReview), None);
}

#[test]
fn a_terminal_is_offered_only_where_there_is_a_worktree_and_the_daemon_can_open_it() {
    let offers = |snapshot: &Snapshot| {
        let task = TaskId::new(1).unwrap();
        snapshot.offers_terminal(&snapshot.projects[0].key.task(task))
    };
    let mut snapshot = with_task(TaskState::NeedsReview);
    assert!(offers(&snapshot));
    assert!(!offers(&with_task(TaskState::Queued)));
    assert!(!offers(&with_task(TaskState::Merged)));

    snapshot.projects[0].knows_terminals = false;
    assert!(!offers(&snapshot), "the daemon is from before");
}
