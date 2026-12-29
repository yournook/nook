//! Groups of projects: in the list, on the board that has the tasks of all their projects,
//! and in the dialogs that change them.

use nook_core::project::ProjectName;
use nook_core::protocol::{ListedProject, Place, ProjectGroup, ProjectList};

use super::*;
use crate::app::{App, Bottom};
use crate::project_group::{Card, Entry};
use crate::theme::Scheme;

/// The groups `(id, name, projects)` as the daemon lists them.
pub(crate) fn groups(groups: &[(&str, &str, &[&str])]) -> Vec<ProjectGroup> {
    let group = |&(id, name, projects): &(&str, &str, &[&str])| ProjectGroup {
        id: id.parse().unwrap(),
        name: name.parse().unwrap(),
        projects: projects.iter().map(|it| it.parse().unwrap()).collect(),
    };
    groups.iter().map(group).collect()
}

/// The entry of the group `id`.
pub(crate) fn group(id: &str) -> Entry {
    Entry::Group(id.parse().unwrap())
}

/// Tells the app that a client changed the groups to `now`. The projects stay.
pub(crate) fn tell_groups(app: &mut App, now: &[(&str, &str, &[&str])]) {
    let projects = app.spaces.iter().map(|space| space.project.clone());
    let projects: Vec<_> = projects.collect();
    let projects: Vec<_> = projects.iter().map(ProjectName::as_str).collect();
    tell_projects(app, &projects, now);
}

/// The same with the `projects` that there are.
pub(crate) fn tell_projects(app: &mut App, projects: &[&str], now: &[(&str, &str, &[&str])]) {
    let listed = projects.iter().map(|name| ListedProject {
        project: project(name),
        label: (*name).to_owned(),
    });
    app.projects_told(&ProjectList {
        leads: app.leads.clone(),
        projects: listed.collect(),
        groups: groups(now),
        place: Place::Elsewhere,
        home: None,
    });
}

/// The projects of the design, of which `app` and `api` are in the group `shop`. The board
/// of `app` is shown.
pub(crate) fn grouped(scheme: Scheme) -> App {
    let mut app = managing(scheme);
    tell_groups(&mut app, &[("shop", "shop", &["app", "api"])]);
    app
}

/// Projects with these tasks, all in the group `shop`, whose board is shown.
pub(crate) fn all_in_shop(projects: &[(&str, Vec<Task>)]) -> App {
    let listed = projects.iter().cloned();
    let listed: Vec<_> = listed.map(|(name, tasks)| (name, name, tasks)).collect();
    let mut app = projects_app(Scheme::Plain, &listed);
    let names: Vec<&str> = projects.iter().map(|&(name, _)| name).collect();
    tell_groups(&mut app, &[("shop", "shop", &names)]);
    app.show_entry(&group("shop"));
    app
}

/// The card of task `number` of `project`.
pub(crate) fn card_in(app: &App, project: &str, number: u64) -> Card {
    let space = app.spaces.by_project(&name(project)).unwrap();
    Card {
        space: space.number,
        task: id(number),
    }
}

/// The chosen card as `project number`.
pub(crate) fn chosen_card(app: &App) -> String {
    let Some(card) = app.spaces.selected() else {
        return "none".to_owned();
    };
    let (space, _) = app.spaces.find(card).expect("it is on the board");
    format!("{} {}", space.project, card.task)
}

/// What the row above the last one says.
pub(crate) fn said(app: &App) -> &str {
    match &app.bottom {
        Bottom::Message(said) | Bottom::Done { text: said, .. } | Bottom::Wrong(said) => said,
        _ => "",
    }
}

/// The rows of the list as they are typed and called, with a space before a project of a
/// group.
pub(crate) fn listed_rows(app: &App) -> Vec<String> {
    let rows = app.spaces.rows().into_iter().map(|row| {
        let number = row
            .number
            .map_or("-".to_owned(), |number| number.to_string());
        let indent = if row.is_member { " " } else { "" };
        match row.entry {
            Entry::Project(project) => format!("{indent}{number} {project}"),
            Entry::Group(id) => format!("{indent}{number} {id}"),
        }
    });
    rows.collect()
}

/// The board of the group `shop` of the design with task 18 of `app` chosen.
pub(crate) fn shop_board(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = grouped(scheme);
    app.show_entry(&group("shop"));
    app.give_the_board_the_keys();
    app.choose(card_in(&app, "app", 18));
    app.settle_details();
    render(&mut app, size.0, size.1);
    give_results(&mut app, like_the_design().1);
    app
}

pub(crate) fn group_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let shop = |keys| {
        let mut app = shop_board(scheme, size);
        press_keys(&mut app, keys);
        app
    };
    let project = |keys| {
        let mut app = grouped(scheme);
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    let mut details = shop("");
    open(&mut details, like_the_design().1, &text_like_the_design);
    vec![
        ("group-board", shop("")),
        ("group-list", shop("\u{10}")),
        ("group-folded", shop("\u{10}z")),
        ("group-project-list", project("\u{10}12")),
        ("group-of-project", project("\u{10}e\t")),
        ("group-new", project("\u{10}3e\tsh")),
        ("group-rename", shop("\u{10}e")),
        ("group-remove", shop("\u{10}D")),
        ("group-new-task", shop("nFix the login\t")),
        ("group-new-task-issues", shop("n\u{14}")),
        ("group-closed", shop("v")),
        ("group-details", details),
    ]
}

#[test]
fn a_group_is_in_the_list_has_a_board_of_its_own_and_is_changed_in_dialogs() {
    crate::golden::golden_screens(&crate::golden::TWO, group_screens);
}
