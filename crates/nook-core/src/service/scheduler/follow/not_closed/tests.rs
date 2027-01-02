//! These tests run no task. How Nook comes to a try is in `follow/tests/not_closed.rs`.

use std::time::Duration;

use tokio::time::Instant;

use super::Unclosed;
use crate::Error;
use crate::records::task::samples::task;
use crate::records::task::{NotClosed, Task, TaskId, TaskState};
use crate::repository::project::ProjectName;
use crate::service::protocol::TaskNotClosed;
use crate::service::scheduler::fixture::App;
use crate::system::error::describe;

fn project(name: &str) -> ProjectName {
    name.parse().unwrap()
}

fn merged(id: u64) -> Task {
    Task {
        id: TaskId::new(id).unwrap(),
        ..task(TaskState::Passed)
    }
}

fn fails(why: &str) -> NotClosed {
    NotClosed::Fails(why.to_owned())
}

struct Tries {
    unclosed: Unclosed,
    task: Task,
    has_torn_down: bool,
    now: Instant,
}

impl Tries {
    fn new() -> Self {
        Self {
            unclosed: Unclosed::default(),
            task: merged(1),
            has_torn_down: false,
            now: Instant::now(),
        }
    }

    /// Returns whether that goes to the log, and after how many minutes the next try is due.
    fn fail(&mut self, why: &str) -> (bool, u64) {
        self.fail_with(fails(why))
    }

    fn fail_with(&mut self, why: NotClosed) -> (bool, u64) {
        let app = project("app");
        let why = (why, self.has_torn_down);
        let is_new = self.unclosed.note(&app, &self.task, true, why, self.now);
        let mut minutes = 0;
        while !self.unclosed.is_due(&app, &self.task, self.now) {
            self.now += Duration::from_mins(1);
            minutes += 1;
        }
        (is_new, minutes)
    }

    fn told(&self) -> Vec<Option<String>> {
        let told = self.unclosed.of(&project("app")).into_iter();
        told.map(|told| told.why).collect()
    }
}

#[test]
fn the_same_error_waits_longer_up_to_an_hour_and_is_logged_once() {
    let mut tries = Tries::new();
    let found: Vec<_> = (0..9).map(|_| tries.fail("busy")).collect();
    let waits = [1, 2, 4, 8, 16, 32, 60, 60, 60];
    let expected: Vec<_> = { (0..).zip(waits) }
        .map(|(number, minutes)| (number == 0, minutes))
        .collect();
    assert_eq!(found, expected);
    // So many tries fit in no power of two.
    for _ in 0..70 {
        assert_eq!(tries.fail("busy"), (false, 60));
    }
    assert_eq!(tries.fail("locked"), (true, 1));
    assert_eq!(tries.fail("locked"), (false, 2));
    assert_eq!(tries.fail("busy"), (true, 1));
}

#[test]
fn a_person_is_told_from_the_second_try_on() {
    let mut tries = Tries::new();
    assert_eq!(tries.told(), Vec::<Option<String>>::new());
    tries.fail("busy");
    assert_eq!(tries.told(), [None]);
    tries.fail("locked");
    assert_eq!(tries.told(), [Some("locked".to_owned())]);
    tries.fail("busy");
    assert_eq!(tries.told(), [Some("busy".to_owned())]);
}

#[test]
fn a_client_hears_whether_the_task_or_what_was_merged_is_in_the_way() {
    let app = project("app");
    let source = || Box::new(Error::other("no login"));
    for (error, by_merge) in [
        (Error::refused("a lock"), false),
        (Error::other("busy"), false),
        (
            Error::MergeUnknown {
                number: 1,
                source: source(),
            },
            true,
        ),
        (
            Error::MergedWithMore {
                number: 1,
                commit: "c0ffee".to_owned(),
            },
            true,
        ),
    ] {
        let mut tries = Tries::new();
        tries.fail_with(NotClosed::from(&error));
        tries.fail_with(NotClosed::from(&error));
        let told = tries.unclosed.of(&app).remove(0);
        assert_eq!(told.why, Some(describe(&error)));
        assert_eq!(told.by_merge, by_merge, "{error}");
        let here = tries.unclosed.why(&app, &tries.task);
        assert_eq!(Some(NotClosed::from(told)), here);
    }
}

#[test]
fn the_first_try_hides_nothing_that_was_shown_before() {
    let app = project("app");
    let mut unclosed = Unclosed::default();
    let now = Instant::now();
    unclosed.note(&app, &merged(1), false, (fails("busy"), false), now);
    assert_eq!(unclosed.of(&app), []);
    unclosed.note(&app, &merged(1), true, (fails("busy"), false), now);
    let told = TaskNotClosed {
        task: TaskId::new(1).unwrap(),
        state_event: merged(1).state_event,
        why: Some("busy".to_owned()),
        by_merge: false,
    };
    assert_eq!(unclosed.of(&app), [told]);
}

#[test]
fn a_moment_in_which_nobody_can_try_counts_as_no_try() {
    let app = project("app");
    let mut tries = Tries::new();
    let now = tries.now;
    tries.unclosed.note_busy(&app, &tries.task, true, now);
    assert_eq!(tries.told(), [None]);
    assert!(tries.unclosed.is_due(&app, &tries.task, now));
    assert_eq!(tries.fail("a lock"), (true, 1));
    assert_eq!(tries.told(), [None]);
    assert_eq!(tries.fail("a lock"), (false, 2));

    let (now, next) = (tries.now, tries.fail("a lock").1);
    assert_eq!(next, 4);
    tries.unclosed.note_busy(&app, &tries.task, true, now);
    assert!(!tries.unclosed.is_due(&app, &tries.task, now));
    assert_eq!(tries.told(), [Some("a lock".to_owned())]);
    tries.task.state_event += 1;
    tries.unclosed.note_busy(&app, &tries.task, false, now);
    assert_eq!(tries.told(), []);
    assert!(tries.unclosed.is_due(&app, &tries.task, now));
}

#[test]
fn a_task_in_another_state_begins_anew() {
    let mut tries = Tries::new();
    tries.fail("busy");
    tries.fail("busy");
    let app = project("app");
    let mut gone_on = tries.task.clone();
    assert_eq!(tries.unclosed.why(&app, &gone_on), Some(fails("busy")));
    gone_on.state_event += 1;
    assert_eq!(tries.unclosed.why(&app, &gone_on), None);
    let soon = tries.now;
    let why = (fails("busy"), false);
    tries.unclosed.note(&app, &tries.task, true, why, soon);
    assert!(!tries.unclosed.is_due(&app, &tries.task, soon));
    tries.task.state_event += 1;
    assert!(tries.unclosed.is_due(&app, &tries.task, soon));
    assert_eq!(tries.fail("busy"), (true, 1));
    assert_eq!(tries.told(), [None]);
}

#[test]
fn each_task_of_each_project_has_its_own_tries() {
    let (app, web) = (project("app"), project("web"));
    let mut unclosed = Unclosed::default();
    let now = Instant::now();
    for (project, id) in [(&app, 2), (&app, 1), (&web, 1)] {
        assert!(unclosed.is_due(project, &merged(id), now));
        let why = (fails(&format!("{} {id}", project.as_str())), false);
        for _ in 0..2 {
            unclosed.note(project, &merged(id), true, why.clone(), now);
        }
        assert!(!unclosed.is_due(project, &merged(id), now));
    }
    let told = |project| {
        let told = unclosed.of(project).into_iter();
        let told = told.map(|told| (told.task.get(), told.why.unwrap()));
        told.collect::<Vec<_>>()
    };
    let of_app = [(1, "app 1".to_owned()), (2, "app 2".to_owned())];
    assert_eq!(told(&app), of_app);
    assert_eq!(told(&web), [(1, "web 1".to_owned())]);

    let tried = |unclosed: &Unclosed, project| {
        let mut ids: Vec<_> = unclosed.tried(project).iter().map(|id| id.get()).collect();
        ids.sort_unstable();
        ids
    };
    assert_eq!(tried(&unclosed, &app), [1, 2]);
    unclosed.forget(&app, &[TaskId::new(1).unwrap()]);
    assert_eq!(tried(&unclosed, &app), [2]);
    assert_eq!(tried(&unclosed, &web), [1]);
}

#[tokio::test]
async fn clients_hear_only_of_what_changes_for_a_person() {
    let app = App::new("");
    let (scheduler, project) = (&app.scheduler, &app.project);
    let mut hears = scheduler.unclosed();
    let fail = |why| {
        scheduler.note_not_closed(project, &merged(1), true, (&Error::other(why), false));
        let is_heard = hears.has_changed().unwrap();
        hears.mark_unchanged();
        is_heard
    };

    let found = ["busy", "busy", "busy", "locked", "locked"].map(fail);

    assert_eq!(found, [true, true, false, true, false]);
    scheduler.forget_unclosed(project, &[merged(1).id]);
    assert!(hears.has_changed().unwrap());
}

/// Such as a teardown that locks the worktree. Other errors can pass by themselves, however often
/// they come.
#[test]
fn nook_gives_up_after_three_tries_that_failed_alike_only_if_a_teardown_has_run() {
    let app = project("app");
    let mut tries = Tries::new();
    for _ in 0..4 {
        tries.fail("a lock");
    }
    tries.has_torn_down = true;
    tries.fail("busy");
    let by_merge = NotClosed::ByMerge("no login".to_owned());
    for _ in 0..3 {
        tries.fail_with(by_merge.clone());
    }
    assert_eq!(tries.told(), [Some("no login".to_owned())]);
    tries.fail("busy");
    tries.fail("busy");

    let why = (fails("busy"), true);
    let (task, now) = (&tries.task, tries.now);
    tries.unclosed.note(&app, task, true, why, now);

    let in_a_year = now + Duration::from_hours(24 * 365);
    assert!(!tries.unclosed.is_due(&app, &tries.task, in_a_year));
    let says = "busy; nook tried it 3 times in a row and does not try again by itself, until you \
                clean or drop the task";
    assert_eq!(tries.told(), [Some(says.to_owned())]);
    tries.task.state_event += 1;
    assert!(tries.unclosed.is_due(&app, &tries.task, now));
}
