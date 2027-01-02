use nook_protocol::earlier::Earlier;
use nook_protocol::event::{BuiltOn, PushFailed, Taken, UpdateConflict};
use nook_protocol::pull_request::{PullRequestStatus, Rules};
use nook_protocol::task::{Task, TaskId, TaskState};

use super::*;
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::text::sentence;
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode};

/// Has the commit `c0de0001` of task 1, which has `now` by now, and is `closed` if there is a
/// state.
fn later(id: u64, now: &str, closed: Option<TaskState>) -> Task {
    Task {
        earlier: vec![Earlier {
            task: TaskId::new(1).unwrap(),
            had: Some("c0de0001".to_owned()),
            now: Some(now.to_owned()),
            closed,
        }],
        ..task(id, TaskState::Passed, "every gate passed", 60)
    }
}

/// Its earlier task has another commit by now.
pub(crate) fn behind() -> Task {
    later(3, "c0de0002", None)
}

/// Its earlier task was merged with changes that conflict with its own.
fn conflicting() -> Task {
    let built_on = BuiltOn {
        start: "c0de0003".to_owned(),
        of: vec![Taken {
            task: TaskId::new(1).unwrap(),
            commit: Some("c0de0001".to_owned()),
        }],
        from_github: Some("c0de0003".to_owned()),
    };
    Task {
        update_conflict: Some(Box::new(UpdateConflict {
            commit: "c0de".to_owned(),
            built_on,
            files: vec!["src/lib.rs".to_owned()],
            base: None,
            left_in: None,
            not_asked: None,
        })),
        ..later(4, "c0de0001", Some(TaskState::Merged))
    }
}

/// Has what task 1 has now. The base branch conflicts with it.
pub(crate) fn conflicting_with_base(state: TaskState) -> Task {
    let mut conflict = conflicting().update_conflict.unwrap();
    conflict.base = Some("main".into());
    Task {
        state,
        update_conflict: Some(conflict),
        ..later(5, "c0de0001", None)
    }
}

fn details_after(scheme: Scheme, size: (u16, u16), overview: Task, key: Option<char>) -> App {
    let shown = results(&overview);
    let mut app = app(scheme, vec![overview]);
    render(&mut app, size.0, size.1);
    open(&mut app, shown, &named);
    if let Some(key) = key {
        app.event(Event::Key(KeyCode::Char(key).into()));
    }
    app
}

pub(crate) fn earlier_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let board = vec![later(2, "c0de0001", None), behind(), conflicting()];
    let mut early = details_after(scheme, size, behind(), Some('p'));
    let form = early.form.as_ref().expect("a dialog is open").number;
    let mut too_early = plan(3, None);
    too_early.target.early = behind().too_early();
    early.answered(answers::plan(form, Ok(too_early)));
    let failed = Task {
        state: TaskState::Failed,
        reason: "checks failed: \"test\" exited with code 1".to_owned(),
        ..behind()
    };
    let details = details_after(scheme, size, behind(), None);
    let update = details_after(scheme, size, failed, Some('U'));
    vec![
        ("earlier", app(scheme, board)),
        ("earlier_details", details),
        ("earlier_update", update),
        ("earlier_pull_request", early),
    ]
}

#[test]
fn a_task_says_what_it_waits_for_and_that_an_earlier_one_changed() {
    crate::golden::golden_screens(earlier_screens);
}

#[test]
fn the_details_say_what_comes_next_for_a_later_task() {
    let failed = Task {
        push_failed: Some(PushFailed {
            commit: "c0de".to_owned(),
            detail: "git merge failed".to_owned(),
            in_update: true,
            tries_again: false,
            base: None,
        }),
        ..later(2, "c0de0001", Some(TaskState::Merged))
    };
    for (task, next) in [
        (
            later(2, "c0de0001", None),
            "Next: a pull request, after the merge",
        ),
        (behind(), "U brings the changes in and runs the gates again"),
        (failed, "U brings the changes in and runs the gates again"),
        (conflicting(), "f lets the agent merge the new changes"),
    ] {
        let mut app = details_after(Scheme::Plain, (160, 34), task, None);
        let screen = text(&render(&mut app, 160, 34));
        assert!(screen.contains(next), "{next}\n{screen}");
    }
}

#[test]
fn the_details_say_once_where_the_task_stands_and_what_changed() {
    let change = "task 1 has commit c0de0002 now, and this one has its commit c0de0001";
    for (state, says) in [
        (
            TaskState::NeedsReview,
            format!("Undecided  1 reason, all looked at · {change}"),
        ),
        (
            TaskState::Passed,
            format!("Undecided  {}", sentence(change)),
        ),
        (
            TaskState::Failed,
            format!("Failed  Every gate passed · {change}"),
        ),
    ] {
        let conflict = "the last changes of main conflict in src/lib.rs";
        let says_base = says.replace(change, conflict);
        let mut tasks = vec![(Task { state, ..behind() }, change, says)];
        // A task passes only once a person has approved it with such a conflict, which is over then.
        if state != TaskState::Passed {
            tasks.push((conflicting_with_base(state), conflict, says_base));
        }
        for (task, about, says) in tasks {
            let mut app = details_after(Scheme::Plain, (200, 34), task, None);
            let screen = text(&render(&mut app, 200, 34));
            let mut rows = screen.lines();
            let row = rows.find(|row| row.contains(&says));
            let row = row.unwrap_or_else(|| panic!("{state}: {says}\n{screen}"));
            assert_eq!(
                row.to_lowercase().matches(about).count(),
                1,
                "{state}\n{screen}"
            );
        }
    }
}

#[test]
fn an_update_is_offered_only_if_it_can_bring_something_in() {
    let behind_in = |state| Task { state, ..behind() };
    for (task, is_offered) in [
        (task(2, TaskState::Passed, "every gate passed", 1), false),
        (later(2, "c0de0001", None), false),
        (later(2, "c0de0001", Some(TaskState::Merged)), true),
        (behind(), true),
        (behind_in(TaskState::NeedsReview), true),
        (behind_in(TaskState::Failed), true),
        (behind_in(TaskState::Error), false),
        (behind_in(TaskState::Verifying), false),
    ] {
        let offered = Action::offered(&task).contains(&Action::Update);
        assert_eq!(offered, is_offered, "{} {:?}", task.state, task.earlier);
    }
}

#[test]
fn the_agent_can_solve_a_conflict_with_the_base_branch_and_an_update_cannot() {
    for state in [TaskState::NeedsReview, TaskState::Failed] {
        let offered = Action::offered(&conflicting_with_base(state));
        assert!(offered.contains(&Action::Fix), "{state}");
        assert!(!offered.contains(&Action::Update), "{state}");
    }
    let without = task(5, TaskState::NeedsReview, "every gate passed", 1);
    assert!(!Action::offered(&without).contains(&Action::Fix));
}

#[test]
fn an_update_that_is_not_possible_says_why() {
    let running = Task {
        state: TaskState::Running,
        ..behind()
    };
    let rejected = Task {
        state: TaskState::Failed,
        previous_state: Some(TaskState::NeedsReview),
        ..behind()
    };
    for (task, why) in [
        (
            later(2, "c0de0001", None),
            "Task 2 has the last changes of the tasks that it needs.",
        ),
        (running, "Task 3 is running, so it cannot be updated."),
        (
            conflicting_with_base(TaskState::NeedsReview),
            "The last changes of main conflict in src/lib.rs. A fix lets the agent of task 5 solve \
             that first.",
        ),
        (
            conflicting_with_base(TaskState::Verifying),
            "Task 5 is verifying, so it cannot be updated.",
        ),
        (rejected, "You rejected task 3, so it cannot be updated."),
    ] {
        let app = details_after(Scheme::Plain, (120, 34), task, Some('U'));
        assert!(app.form.is_none(), "{why}");
        assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
    }
}

/// `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`
#[test]
fn an_update_for_the_pull_request_names_its_base_branch() {
    let status = PullRequestStatus {
        base: "develop".into(),
        rules: Rules::Behind,
        ..github()
    };
    let behind = with_status(1, status, 60);
    let mut app = details_after(Scheme::Plain, (120, 34), behind, Some('U'));
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("What develop has now is merged into its branch"),
        "{shown}"
    );
}
