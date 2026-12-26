//! What a worktree takes on the disk, in the details of its task, and what all worktrees of a
//! project take, in the dialog about the project.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_core::config::OnFail;
use nook_core::disk_use::{DiskUse, ProjectDiskUse};
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::task::{Task, TaskId};

use super::answers::Asked;
use super::*;
use crate::app::App;
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::project_form::Change;
use crate::project_form::disk::Said;
use crate::reader::Results;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);

fn minutes_ago(minutes: u64) -> SystemTime {
    now() - Duration::from_mins(minutes)
}

/// Task 11 of [`like_the_design`], which passed and has a worktree that was measured.
fn with_a_size() -> (Task, Results) {
    let (mut tasks, _) = like_the_design();
    let overview = by_id(&mut tasks, 11).clone();
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    results.details.disk = Some(DiskUse {
        bytes: 6_100_000_000,
        is_complete: true,
        reclaimable_bytes: Some(5_800_000_000),
        measured_at: minutes_ago(3),
    });
    (overview, results)
}

/// The details of the task, with what is said about the disk chosen.
fn details_with_a_size(scheme: Scheme, size: (u16, u16)) -> App {
    let (overview, results) = with_a_size();
    let (tasks, _) = like_the_design();
    let mut app = app(scheme, tasks);
    put(&mut app, overview);
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(&mut app, size.0, size.1);
    open(&mut app, results, &text_like_the_design);
    // The logs of the setup and of the agent are below it.
    press_keys(&mut app, "Gkk");
    app
}

/// What the dialog about a project is told in the pictures.
pub(crate) fn eight_worktrees() -> ProjectDiskUse {
    ProjectDiskUse {
        worktrees: 8,
        incomplete: 1,
        bytes: 41_270_000_000,
        reclaimable_bytes: 38_000_000_000,
        reclaimable_unknown: 0,
        oldest_measured_at: Some(minutes_ago(180)),
    }
}

/// What the daemon says to the dialog `form`.
pub(crate) fn disk_answer(form: u64, said: Said) -> Answer {
    let got = said.map(|disk| {
        Got::Response(Response::Tasks {
            tasks: Vec::new(),
            next: None,
            issues: None,
            stop: None,
            hints: Vec::new(),
            disk,
        })
    });
    let then = Then::Disk { form };
    Answer { then, got }
}

/// The dialog about the project `app`, which has asked, and its number.
fn asking() -> (App, u64) {
    let mut app = managing(Scheme::Plain);
    app.clock = now();
    type_keys(&mut app, "we");
    let asked = answers::all(&std::mem::take(&mut app.asks));
    let [(form, Asked::Disk(project))] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(*project, name("app"));
    (app, *form)
}

/// The rows of the dialog about the disk, and the one after them.
fn rows(app: &mut App) -> Vec<String> {
    let screen = text(&render(app, SIZE.0, SIZE.1));
    let rows = screen.lines().skip_while(|row| !row.contains(" disk "));
    let inside = |row: &str| {
        let (_, row) = row.split_once("disk ").unwrap_or(("", row));
        let row = row.rsplit('│').nth(1).unwrap_or(row);
        row.trim().to_owned()
    };
    rows.map(inside).take(3).collect()
}

pub(crate) fn disk_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    vec![("details-disk", details_with_a_size(scheme, size))]
}

#[test]
fn the_details_say_what_the_worktree_takes_on_the_disk() {
    crate::golden::golden_screens(&crate::golden::TWO, disk_screens);
}

#[test]
fn the_age_of_the_number_goes_on_while_the_details_are_open() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    let mut says = |ago: &str, after: Duration| {
        let terminal = render_at(&mut app, now() + after, SIZE);
        let screen = text(terminal.backend().buffer());
        let row = |row: &str| row.contains("▸ 6.1 GB, up to 5.8 GB can go") && row.contains(ago);
        assert!(screen.lines().any(row), "{screen}");
    };
    says(" 3m ago", Duration::ZERO);
    says(" 2h ago", Duration::from_hours(2));
}

#[test]
fn the_details_say_nothing_about_a_worktree_that_was_not_measured() {
    let (_, mut results) = with_a_size();
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    results.details.disk = None;
    open(&mut app, results, &text_like_the_design);
    let screen = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(!screen.contains("disk"), "{screen}");
}

/// Goes on as the loop does after `later`, and returns the tasks whose size is asked for.
fn follows(app: &mut App, later: Duration) -> Vec<(ProjectName, TaskId)> {
    app.clock = now() + later;
    app.follow_disk();
    let asks = std::mem::take(&mut app.asks).into_iter();
    let asked = asks.map(|Ask { want, then }| match (want, then) {
        (Want::Daemon(request), Then::DiskOf { project, task }) => {
            let expected = Request::ShowTask {
                project: project.clone(),
                task,
            };
            assert_eq!(*request, expected);
            (project, task)
        }
        other => panic!("{other:?}"),
    });
    asked.collect()
}

/// What the daemon says of `task` in `project`: that its worktree takes `gigabytes`.
fn takes(project: &str, task: TaskId, gigabytes: Result<u64, &str>) -> Answer {
    let got = gigabytes.map(|gigabytes| {
        let mut details = with_a_size().1.details;
        let disk = details.disk.as_mut().unwrap();
        (disk.bytes, disk.measured_at) = (gigabytes * 1_000_000_000, now());
        Got::Response(Response::TaskDetails(Box::new(details)))
    });
    let project = name(project);
    Answer {
        then: Then::DiskOf { project, task },
        got: got.map_err(str::to_owned),
    }
}

/// The row of the details about the disk.
fn row_of_the_task(app: &mut App) -> String {
    let screen = text(&render_at(app, now(), SIZE).backend().buffer().clone());
    // What the chosen item is about is said a second time, beside the list.
    let is_in_the_list = |row: &&str| row.contains("▸ ") && row.contains(" GB can go ");
    let row = screen.lines().find(is_in_the_list);
    row.unwrap_or_else(|| panic!("{screen}")).to_owned()
}

#[test]
fn open_details_ask_for_the_last_number_from_time_to_time() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    app.asks.clear();
    let task = with_a_size().0.id;
    let asked = [(name("app"), task)];
    let at = Duration::from_secs;
    assert_eq!(follows(&mut app, at(0)), asked);
    // The answer has not come.
    assert_eq!(follows(&mut app, at(600)), []);
    app.answered(takes("app", task, Ok(7)));
    assert!(row_of_the_task(&mut app).contains("▸ 7 GB, up to 5.8 GB can go"));
    assert!(row_of_the_task(&mut app).contains(" 0s ago"));

    assert_eq!(follows(&mut app, at(0)), [], "it has just asked");
    assert_eq!(follows(&mut app, at(4)), []);
    assert_eq!(follows(&mut app, at(5)), asked);
    // An error leaves what is there, and the UI tries it again.
    app.answered(takes("app", task, Err("no daemon")));
    assert!(row_of_the_task(&mut app).contains("▸ 7 GB, up to"));
    assert_eq!(follows(&mut app, at(9)), []);
    assert_eq!(follows(&mut app, at(10)), asked);
    app.answered(takes("app", task, Ok(8)));
    // The clock was set back.
    assert_eq!(follows(&mut app, at(8)), asked);
    app.answered(takes("app", task, Ok(8)));

    app.details = None;
    assert_eq!(follows(&mut app, at(8)), []);
    app.open_details();
    assert_eq!(follows(&mut app, at(8)), asked, "they are opened again");
}

#[test]
fn open_details_do_not_offer_any_longer_what_nook_has_removed() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    app.asks.clear();
    let task = with_a_size().0.id;
    assert_eq!(follows(&mut app, Duration::ZERO).len(), 1);
    assert!(row_of_the_task(&mut app).contains("up to 5.8 GB can go"));

    let mut details = with_a_size().1.details;
    details.disk = None;
    let project = name("app");
    app.answered(Answer {
        then: Then::DiskOf { project, task },
        got: Ok(Got::Response(Response::TaskDetails(Box::new(details)))),
    });
    let screen = text(&render(&mut app, SIZE.0, SIZE.1));
    assert!(!screen.contains("can go"), "{screen}");
}

#[test]
fn open_details_name_what_nook_keeps_as_long_as_it_is_there() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    let task = with_a_size().0.id;
    let mut says = |places: &[&str]| {
        let mut details = with_a_size().1.details;
        details.kept_output = places.iter().map(PathBuf::from).collect();
        let project = name("app");
        app.clock = now();
        app.disk_asked = None;
        app.follow_disk();
        app.answered(Answer {
            then: Then::DiskOf { project, task },
            got: Ok(Got::Response(Response::TaskDetails(Box::new(details)))),
        });
        press_keys(&mut app, "gg");
        text(&render(&mut app, SIZE.0, SIZE.1))
    };
    let title = "taken out of the worktree and kept";
    let before = says(&[]);
    assert!(!before.contains(title), "{before}");

    let screen = says(&["/t/7.kept/1", "/t/7.kept/2"]);
    assert!(screen.contains(title), "{screen}");
    let is_row = |row: &str| row.contains(" /t/7.kept/1 ") && row.contains(" 2 ");
    assert!(screen.lines().any(is_row), "{screen}");

    let after = says(&[]);
    assert!(!after.contains(title), "{after}");
}

#[test]
fn what_nook_keeps_is_shown_with_each_place_and_what_to_do() {
    let (_, mut results) = with_a_size();
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    // A program can have made a name with a line break in it.
    let places = ["/t/7.kept/1", "/t/7\n.kept/2"].map(PathBuf::from);
    results.details.kept_output = places.to_vec();
    open(&mut app, results, &text_like_the_design);
    // It is right below what was asked.
    press_keys(&mut app, "ggj");
    let screen = text(&render(&mut app, SIZE.0, SIZE.1));
    let title = "what Nook took out of the worktree and kept";
    for says in [title, "/t/7.kept/1", ".kept/2", "Nook never does."] {
        assert!(screen.contains(says), "{says}: {screen}");
    }
}

#[test]
fn a_number_of_the_project_shown_before_is_not_shown() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    app.asks.clear();
    let task = with_a_size().0.id;
    assert_eq!(follows(&mut app, Duration::ZERO), [(name("app"), task)]);
    // Another project has a task with the same number.
    app.spaces.shown_mut().project = name("other");
    app.answered(takes("app", task, Ok(7)));
    assert!(row_of_the_task(&mut app).contains("▸ 6.1 GB"));
    assert_eq!(follows(&mut app, Duration::ZERO), [(name("other"), task)]);
}

#[test]
fn a_number_of_another_task_or_project_is_not_shown() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    app.asks.clear();
    let task = with_a_size().0.id;
    let other = TaskId::new(5).unwrap();
    assert_eq!(follows(&mut app, Duration::ZERO).len(), 1);
    for (project, of) in [("app", other), ("other", task)] {
        app.answered(takes(project, of, Ok(7)));
        assert!(row_of_the_task(&mut app).contains("▸ 6.1 GB"));
        assert_eq!(follows(&mut app, Duration::from_mins(9)), []);
    }

    // Others are opened before the answer comes.
    app.details.as_mut().unwrap().task = other;
    app.answered(takes("app", task, Ok(7)));
    let shown = app.details.as_ref().unwrap().reading.results.as_ref();
    assert_eq!(shown.unwrap().details.disk, with_a_size().1.details.disk);
    let asked = [(name("app"), other)];
    assert_eq!(follows(&mut app, Duration::ZERO), asked);
}

#[test]
fn the_dialog_says_what_the_daemon_knows_or_why_it_says_nothing() {
    let (mut app, form) = asking();
    assert_eq!(rows(&mut app), ["asking…", "", ""]);
    let long = [
        "41.3 GB in 8 worktrees, up to 38 GB can go, 1 not",
        "fully measured, the oldest 3h ago",
        "",
    ];
    let error = "no\ndaemon".to_owned();
    for (said, expected) in [
        (Ok(Some(Box::new(eight_worktrees()))), long),
        (Ok(None), ["not known", "", ""]),
        (Err(error), ["not known, no daemon", "", ""]),
    ] {
        app.answered(disk_answer(form, said));
        assert_eq!(rows(&mut app), expected);
    }
}

/// Goes on as the loop does `later`, and returns which dialogs ask for the sum of which project.
fn sums_asked(app: &mut App, later: u64) -> Vec<(u64, Asked)> {
    app.clock = now() + Duration::from_secs(later);
    app.follow_disk();
    answers::all(&std::mem::take(&mut app.asks))
}

#[test]
fn the_open_dialog_asks_for_the_last_sum_from_time_to_time() {
    let (mut app, form) = asking();
    let asked = [(form, Asked::Disk(name("app")))];
    // The answer to the question at the opening has not come.
    assert_eq!(sums_asked(&mut app, 600), []);
    app.answered(disk_answer(form, Ok(Some(Box::new(eight_worktrees())))));
    assert_eq!(sums_asked(&mut app, 4), []);
    assert_eq!(sums_asked(&mut app, 5), asked);
    // An error leaves what is there, and the UI tries it again.
    app.answered(disk_answer(form, Err("no daemon".to_owned())));
    assert!(rows(&mut app)[0].starts_with("41.3 GB in 8 worktrees"));
    assert_eq!(sums_asked(&mut app, 9), []);
    assert_eq!(sums_asked(&mut app, 10), asked);
    // Nook has removed the output meanwhile.
    let less = ProjectDiskUse {
        bytes: 3_270_000_000,
        reclaimable_bytes: 0,
        ..eight_worktrees()
    };
    app.answered(disk_answer(form, Ok(Some(Box::new(less)))));
    assert!(rows(&mut app)[0].starts_with("3.3 GB in 8 worktrees"));

    type_keys(&mut app, "\u{1b}");
    assert_eq!(sums_asked(&mut app, 60), [], "it is closed");
}

#[test]
fn a_dialog_that_does_not_show_the_sum_does_not_ask_for_it() {
    let mut app = managing(Scheme::Plain);
    app.asks.clear();
    app.open_project_form(Change::Remove(name("app")));
    assert!(app.project_form.is_some());
    assert_eq!(sums_asked(&mut app, 60), []);
}

#[test]
fn an_answer_is_only_for_the_dialog_that_asked() {
    let (mut app, form) = asking();
    type_keys(&mut app, "\u{1b}");
    app.answered(disk_answer(form, Ok(None)));
    assert!(app.project_form.is_none());
    type_keys(&mut app, "e");
    app.answered(disk_answer(form, Ok(None)));
    assert_eq!(rows(&mut app)[0], "asking…");
}
