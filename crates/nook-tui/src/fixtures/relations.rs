//! Tasks that depend on each other.

use nook_protocol::dependency::{Blocker, BlockerStatus, Holder};
use nook_protocol::issue::known::IssueRef;
use nook_protocol::queue::{Priority, Turn};
use nook_protocol::status::StartedAt;
use nook_protocol::task::{Task, TaskId, TaskState};

use super::*;
use crate::app::App;
use crate::theme::Scheme;

/// The task `id` in Waiting at `place`, which needs the tasks `on`. They are not done.
pub(crate) fn waits_for(id: u64, on: &[(u64, TaskState)], place: Option<u32>) -> Task {
    let holders = on.iter().map(|&(id, state)| Holder {
        task: TaskId::new(id).unwrap(),
        state,
    });
    let holders: Vec<Holder> = holders.collect();
    let waiting = task(id, TaskState::Waiting, "a task is not done", 40);
    Task {
        after: holders.iter().map(|holder| holder.task).collect(),
        held_back_by: holders,
        turn: Some(Box::new(Turn {
            since: waiting.state_since,
            place,
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: Vec::new(),
        })),
        ..waiting
    }
}

/// The issue `number` of the same repository as a blocker with this `status`.
pub(crate) fn blocker(number: u64, status: BlockerStatus) -> Blocker {
    Blocker {
        issue: IssueRef {
            repository: None,
            number,
        },
        status,
    }
}

/// Task 1 is merged, and 2 runs, which needed it. 3 and 4 wait for 2, and 5 waits for 3, so
/// that 2, 3, and 5 are a chain. 7 is held back by 6, which failed, and 8 by an open issue.
pub(crate) fn related_tasks() -> Vec<Task> {
    use TaskState::{Failed, Merged, Running, Waiting};
    let titled = |title: &str, task: Task| Task {
        prompt: Some(title.to_owned()),
        ..task
    };
    vec![
        titled("Read the old config", task(1, Merged, "merged", 900)),
        titled(
            "Parse the new config",
            Task {
                after: vec![TaskId::new(1).unwrap()],
                ..task(2, Running, "setup finished", 240)
            },
        ),
        titled(
            "Move the settings",
            Task {
                priority: Priority::Urgent,
                ..waits_for(3, &[(2, Running)], Some(1))
            },
        ),
        titled(
            "Write the manual",
            Task {
                priority: Priority::Low,
                ..waits_for(4, &[(2, Running)], Some(3))
            },
        ),
        titled(
            "Drop the old settings",
            waits_for(5, &[(3, Waiting)], Some(2)),
        ),
        titled("Sort the export", task(6, Failed, "checks failed", 300)),
        titled("Send the export", waits_for(7, &[(6, Failed)], None)),
        titled(
            "Translate the menu",
            Task {
                issue: Some(issue(52)),
                blocked_by: vec![blocker(9, BlockerStatus::Open)],
                ..waits_for(8, &[], None)
            },
        ),
    ]
}

/// The results of the task `id` of `app`. Task 2 started with the changes of task 1.
pub(crate) fn results_of(app: &App, id: TaskId) -> Results {
    let mut found = results(app.spaces.shown().live.task(id).unwrap());
    if id.get() == 2 {
        found.details.start = Some(StartedAt {
            commit: "1f3c5a7d9b".to_owned(),
            contains: vec![TaskId::new(1).unwrap()],
        });
    }
    if found.details.task.state.is_pending() {
        found.details.logs.clear();
    }
    found
}

/// The board of [`related_tasks`] with the task `id` selected.
pub(crate) fn related(scheme: Scheme, id: u64) -> App {
    let mut app = app(scheme, related_tasks());
    app.spaces.shown_mut().select(TaskId::new(id).unwrap());
    app.settle_details();
    app
}

/// The same with the details of that task open.
pub(crate) fn related_details(scheme: Scheme, id: u64) -> App {
    let mut app = related(scheme, id);
    app.open_details();
    app.settle_details();
    let results = results_of(&app, TaskId::new(id).unwrap());
    give_results(&mut app, results);
    app
}

/// A task with one before it and one after it, one that is held back by a failed one, and the
/// details of one that waits and of one that runs.
pub(crate) fn relations_screens(scheme: Scheme, _: (u16, u16)) -> Vec<(&'static str, App)> {
    let mut runs = related_details(scheme, 2);
    press_keys(&mut runs, "G\nG");
    vec![
        ("relations", related(scheme, 3)),
        ("relations_held", related(scheme, 7)),
        ("relations_details", related_details(scheme, 3)),
        ("relations_details_runs", runs),
    ]
}

#[test]
fn the_board_and_the_details_show_how_tasks_belong_together() {
    crate::golden::golden_screens(relations_screens);
}
