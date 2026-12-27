//! Apps with several projects or none, and the dialogs about a project.

use std::path::PathBuf;

use nook_core::protocol::{Response, Snapshot};
use nook_core::subscription::Slots;
use nook_core::task::{Task, TaskState};

use super::*;
use crate::app::{App, Update};
use crate::space::Spaces;
use crate::theme::{Depth, Scheme, Theme};

/// An app that follows several projects, `(name, label, tasks)` for each, in this
/// order, with the first one shown. Each has its tasks as after a snapshot, and the
/// [worktrees](eight_worktrees) of the pictures.
pub(crate) fn projects_app(scheme: Scheme, projects: &[(&str, &str, Vec<Task>)]) -> App {
    let mut spaces = Spaces::new();
    for (name, label, _) in projects {
        spaces.insert(&project(name), (*label).to_owned());
    }
    let mut app = App::new(spaces, Theme::new(scheme, Depth::Exact));
    for (number, (_, _, tasks)) in (1..).zip(projects) {
        let tasks = tasks.clone();
        app.daemon(
            number,
            Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
        );
        let slots = Slots {
            max_parallel: std::num::NonZeroUsize::new(4),
            used: 0,
        };
        app.daemon(number, Update::Message(Response::Slots(slots)));
        let disk = Response::WorktreesDisk(eight_worktrees());
        app.daemon(number, Update::Message(disk));
    }
    app
}

/// An app without a project.
pub(crate) fn no_project(scheme: Scheme) -> App {
    let spaces = Spaces::new();
    App::new(spaces, Theme::new(scheme, Depth::Exact))
}

/// The projects of the pictures in `docs/terminal-ui-design.md`. `app` is shown.
/// A task of `api` began to need the user while the board of `app` was open, so
/// `api` has a mark.
pub(crate) fn four_projects(scheme: Scheme) -> App {
    let api = vec![
        task(1, TaskState::NeedsReview, "the task changed nothing", 600),
        task(2, TaskState::Failed, "test: exit code 101", 300),
        task(3, TaskState::Running, "started", 20),
        task(4, TaskState::Passed, "all checks passed", 3600),
    ];
    let website = vec![task(1, TaskState::Passed, "all checks passed", 7200)];
    let (tasks, _) = like_the_design();
    let mut app = projects_app(
        scheme,
        &[
            ("app", "app", tasks),
            ("api", "api", api),
            ("website", "website", website),
            ("docs", "docs", Vec::new()),
        ],
    );
    if let Some(space) = app.spaces.by_number_mut(2) {
        space.is_marked = true;
    }
    app
}

/// The home directory of the person in the tests of the dialogs about a project.
pub(crate) const HOME: &str = "/home/dev";

/// The Git repositories that the dialog that adds a project finds, in the order
/// of the design.
pub(crate) fn repositories() -> Vec<PathBuf> {
    let folders = [
        "shop/api",
        "blog/api",
        "src/billing",
        "src/Design System",
        "work/reports",
        "work/price-importer",
    ];
    folders
        .map(|folder| PathBuf::from(HOME).join(folder))
        .to_vec()
}

/// The projects of the design, as a person who manages them has them: the home
/// directory is known, so that paths are shown with `~`.
pub(crate) fn managing(scheme: Scheme) -> App {
    let mut app = four_projects(scheme);
    app.home = Some(PathBuf::from(HOME));
    app
}

/// `count` projects with a task or two each, of which the `shown`th is shown. The
/// third has a label in Japanese and the fifth one that is too long.
pub(crate) fn many_projects(scheme: Scheme, count: usize, shown: usize) -> App {
    let names: Vec<String> = (1..=count)
        .map(|number| format!("project-{number}"))
        .collect();
    let all: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(at, name)| {
            let label = match at {
                2 => "検索結果の並べ替え",
                4 => "a project with a very long name",
                _ => name,
            };
            let number = u64::try_from(at).unwrap_or(0) + 1;
            let state = if at % 3 == 0 {
                TaskState::NeedsReview
            } else {
                TaskState::Running
            };
            let tasks = vec![
                task(1, state, "why", 60),
                task(2, TaskState::Passed, "all checks passed", 600 * number),
            ];
            (name.as_str(), label, tasks)
        })
        .collect();
    let mut app = projects_app(scheme, &all);
    app.show(&names[shown].parse().unwrap());
    app
}
