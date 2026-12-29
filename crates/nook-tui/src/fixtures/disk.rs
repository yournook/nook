//! What a worktree takes on the disk, in the details of its task, and what all worktrees of a
//! project take, in the dialog about the project.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_core::config::OnFail;
use nook_core::disk_use::{DiskUse, ProjectDiskUse, TaskDisk, WorktreesDisk};
use nook_core::protocol::Response;
use nook_core::task::{Task, TaskId};

use super::*;
use crate::app::{App, Update};
use crate::asker::Then;
use crate::project_form::Change;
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
    results.details.disk = Some(takes(6));
    (overview, results)
}

/// What a worktree takes that has a bit more than so many `gigabytes`.
fn takes(gigabytes: u64) -> DiskUse {
    DiskUse {
        bytes: gigabytes * 1_000_000_000 + 100_000_000,
        is_complete: true,
        reclaimable_bytes: Some(5_800_000_000),
        measured_at: minutes_ago(3),
    }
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

/// What the dialog about a project says in the pictures.
pub(crate) fn eight_worktrees() -> WorktreesDisk {
    let all = ProjectDiskUse {
        worktrees: 8,
        incomplete: 1,
        bytes: 41_270_000_000,
        reclaimable_bytes: 38_000_000_000,
        reclaimable_unknown: 0,
        oldest_measured_at: Some(minutes_ago(180)),
    };
    WorktreesDisk {
        tasks: Vec::new(),
        all,
    }
}

/// Lets the daemon tell what the worktrees of the project `number` take.
fn tell(app: &mut App, number: u64, told: WorktreesDisk) {
    app.daemon(number, Update::Message(Response::WorktreesDisk(told)));
}

/// Lets the daemon tell these tasks of the shown project.
fn tell_tasks(app: &mut App, tasks: Vec<TaskDisk>) {
    let number = app.spaces.shown().number;
    let all = ProjectDiskUse::default();
    tell(app, number, WorktreesDisk { tasks, all });
}

/// The rows of the dialog about the disk, and the one after them.
fn rows(app: &mut App) -> Vec<String> {
    let screen = text(&render(app, SIZE.0, SIZE.1));
    // A task on the board can have the word in its title.
    let rows = { screen.lines() }.skip_while(|row| !row.contains("│ disk "));
    // The board beside the dialog has such lines too.
    let mut rows = rows.peekable();
    let first = rows.peek().expect("the dialog has the row");
    let left = first.split("│ disk ").next().unwrap().chars().count();
    let inside = |row: &str| {
        let row = row.chars().skip(left + 1).take_while(|it| *it != '│');
        let row: String = row.collect();
        row.trim().trim_start_matches("disk ").trim().to_owned()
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

/// The row of the details about the disk, or nothing if there is none.
fn row_of_the_task(app: &mut App) -> String {
    let screen = text(&render_at(app, now(), SIZE).backend().buffer().clone());
    // What the chosen item is about is said a second time, beside the list.
    let is_in_the_list = |row: &&str| row.contains("▸ ") && row.contains(" GB can go ");
    let row = screen.lines().find(is_in_the_list);
    row.unwrap_or_default().to_owned()
}

/// With `--host`, each question of its own is a login to the other machine.
#[test]
fn open_details_say_what_the_daemon_tells_and_ask_for_nothing() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    app.asks.clear();
    let task = with_a_size().0.id;
    let of = |task, gigabytes| TaskDisk {
        disk: Some(takes(gigabytes)),
        ..TaskDisk::unknown(task)
    };
    let revision = |app: &App| app.details.as_ref().unwrap().reading.revision;
    let before = revision(&app);
    assert!(row_of_the_task(&mut app).contains("▸ 6.1 GB, up to 5.8 GB can go"));

    let other = TaskId::new(5).unwrap();
    tell_tasks(&mut app, vec![of(other, 8), of(task, 7)]);
    assert!(row_of_the_task(&mut app).contains("▸ 7.1 GB, up to 5.8 GB can go"));

    // What was read before that is older, also if it comes later.
    give_results(&mut app, with_a_size().1);
    assert!(row_of_the_task(&mut app).contains("▸ 7.1 GB"));

    // Nook has removed the output, so it does not offer it any longer.
    tell_tasks(&mut app, vec![of(other, 8)]);
    assert_eq!(row_of_the_task(&mut app), "");
    // A dialog about the results would take another revision for new ones.
    assert_eq!(revision(&app), before);
    assert!(app.asks.is_empty(), "{:?}", app.asks);
}

#[test]
fn open_details_name_what_nook_keeps_as_long_as_it_is_there() {
    let mut app = details_with_a_size(Scheme::Plain, SIZE);
    let task = with_a_size().0.id;
    let mut says = |places: &[&str]| {
        let told = TaskDisk {
            disk: Some(takes(6)),
            kept_output: places.iter().map(PathBuf::from).collect(),
            ..TaskDisk::unknown(task)
        };
        tell_tasks(&mut app, vec![told]);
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
fn the_dialog_says_what_the_daemon_tells_about_its_project_and_asks_for_nothing() {
    let mut app = managing(Scheme::Plain);
    app.clock = now();
    type_keys(&mut app, "\u{10}je");
    let form = app.project_form.as_ref().unwrap();
    assert_eq!(form.change, Change::Rename(name("api")));
    // Only what its lead may do is asked for.
    assert!(matches!(app.asks[..], [ref ask] if matches!(ask.then, Then::LeadMay { .. })));
    app.asks.clear();
    // The dialog is not about the one that is shown.
    assert!(app.spaces.show(&name("app")));
    let numbers = ["app", "api"].map(|project| {
        let space = app.spaces.by_project(&name(project));
        space.unwrap().number
    });
    let long = [
        "41.3 GB in 8 worktrees, up to 38 GB can go, 1 not",
        "fully measured, the oldest 3h ago",
        "",
    ];
    assert_eq!(rows(&mut app), long);

    let less = WorktreesDisk {
        all: ProjectDiskUse {
            bytes: 3_270_000_000,
            reclaimable_bytes: 0,
            ..eight_worktrees().all
        },
        ..WorktreesDisk::default()
    };
    tell(&mut app, numbers[0], less.clone());
    assert_eq!(rows(&mut app), long, "it is of another project");
    tell(&mut app, numbers[1], less);
    assert!(rows(&mut app)[0].starts_with("3.3 GB in 8 worktrees"));
    assert!(app.asks.is_empty(), "{:?}", app.asks);
}

/// Such as while the daemon cannot be reached.
#[test]
fn the_dialog_says_so_if_the_daemon_has_told_nothing_yet() {
    let rows = crate::project_form::disk::rows(None, 60, now());
    assert_eq!(rows, ["not known", ""]);
}
