use std::path::Path;
use std::sync::atomic::Ordering;

use nook_protocol::project::{DisplayName, Project, ProjectName};
use nook_protocol::task::TaskId;

use super::{Space, Spaces};

pub(crate) fn project(name: &str, git_dir: &str) -> Project {
    let name: ProjectName = name.parse().unwrap();
    Project {
        display_name: DisplayName::from(&name),
        name,
        git_dir: git_dir.into(),
    }
}

fn spaces(names: &[&str]) -> Spaces {
    let mut spaces = Spaces::new();
    for name in names {
        spaces.insert(
            &project(name, &format!("/code/{name}/.git")),
            (*name).to_owned(),
        );
    }
    spaces
}

fn shown(spaces: &Spaces) -> &str {
    spaces.shown().project.as_str()
}

#[test]
fn the_first_project_is_shown_and_the_spaces_keep_the_order_of_adding() {
    let spaces = spaces(&["api", "web", "docs"]);

    assert_eq!(shown(&spaces), "api");
    let names: Vec<_> = spaces.iter().map(|space| space.project.as_str()).collect();
    assert_eq!(names, ["api", "web", "docs"]);
}

#[test]
fn each_space_has_a_number_of_its_own_that_is_not_given_again() {
    let mut spaces = spaces(&["api", "web"]);
    let numbers: Vec<_> = spaces.iter().map(|space| space.number).collect();
    assert_eq!(numbers, [1, 2]);

    spaces.remove(&"web".parse().unwrap());
    let again = spaces.insert(&project("web", "/code/web/.git"), "web".to_owned());

    assert_eq!(again, 3, "a project that is added again is a new space");
    assert!(spaces.by_number_mut(2).is_none());
    assert!(spaces.by_number_mut(again).is_some());
}

#[test]
fn the_folder_is_the_parent_of_a_git_directory_called_dot_git_and_else_the_git_directory() {
    let mut spaces = Spaces::new();
    spaces.insert(&project("api", "/code/api/.git"), "api".to_owned());
    spaces.insert(&project("bare", "/code/bare.git"), "bare".to_owned());

    let folders: Vec<_> = spaces.iter().map(|space| space.folder.as_path()).collect();

    assert_eq!(
        folders,
        [Path::new("/code/api"), Path::new("/code/bare.git")]
    );
}

#[test]
fn a_project_is_shown_by_its_name_and_an_unknown_name_changes_nothing() {
    let mut spaces = spaces(&["api", "web"]);

    assert!(spaces.show(&"web".parse().unwrap()));
    assert_eq!(shown(&spaces), "web");
    assert!(!spaces.show(&"nope".parse().unwrap()));
    assert_eq!(shown(&spaces), "web");
}

#[test]
fn spaces_are_found_by_number_and_by_project() {
    let mut spaces = spaces(&["api", "web"]);
    let web: ProjectName = "web".parse().unwrap();

    assert_eq!(spaces.by_number_mut(2).unwrap().project, web);
    assert_eq!(spaces.by_project(&web).unwrap().number, 2);
    assert!(spaces.by_project_mut(&web).is_some());
    assert!(spaces.by_project(&"nope".parse().unwrap()).is_none());
    assert!(spaces.by_number_mut(9).is_none());
}

#[test]
fn removing_the_shown_project_shows_the_one_that_takes_its_place() {
    let mut spaces = spaces(&["api", "web", "docs"]);
    spaces.show(&"web".parse().unwrap());

    spaces.remove(&"web".parse().unwrap());
    assert_eq!(shown(&spaces), "docs");
    spaces.remove(&"docs".parse().unwrap());
    assert_eq!(shown(&spaces), "api");
    spaces.remove(&"nope".parse().unwrap());
    assert_eq!(shown(&spaces), "api");
}

#[test]
fn removing_a_project_before_the_shown_one_keeps_the_shown_one() {
    let mut spaces = spaces(&["api", "web", "docs"]);
    spaces.show(&"docs".parse().unwrap());

    spaces.remove(&"api".parse().unwrap());

    assert_eq!(shown(&spaces), "docs");
}

/// The projects with their labels, as the registry lists them.
fn listed(names: &[(&str, &str)]) -> Vec<(Project, String)> {
    let make = |(name, label): &(&str, &str)| {
        let project = project(name, &format!("/code/{name}/.git"));
        (project, (*label).to_owned())
    };
    names.iter().map(make).collect()
}

fn labels(spaces: &Spaces) -> Vec<(&str, &str)> {
    let all = spaces.iter();
    all.map(|space| (space.project.as_str(), space.label.as_str()))
        .collect()
}

#[test]
fn fitting_keeps_what_stays_and_inserts_what_is_new_at_its_place_and_removes_what_is_gone() {
    let mut spaces = spaces(&["api", "docs", "old"]);
    spaces.show(&"docs".parse().unwrap());
    let docs = spaces.shown_mut();
    docs.select(TaskId::new(7).unwrap());
    docs.scroll = [1, 2, 3, 4];

    let fitted = spaces.fit(&listed(&[
        ("api", "api"),
        ("web", "web"),
        ("docs", "docs"),
        ("blog", "blog"),
    ]));

    assert_eq!(
        labels(&spaces),
        [
            ("api", "api"),
            ("web", "web"),
            ("docs", "docs"),
            ("blog", "blog")
        ]
    );
    assert_eq!(shown(&spaces), "docs", "the shown project stays shown");
    assert!(!fitted.shown_is_gone);
    assert_eq!(spaces.shown().selected, Some(TaskId::new(7).unwrap()));
    assert_eq!(spaces.shown().scroll, [1, 2, 3, 4]);
    let numbers: Vec<_> = spaces.iter().map(|space| space.number).collect();
    assert_eq!(numbers, [1, 4, 2, 5], "what stays keeps its number");
    let added: Vec<_> = fitted.added.iter().map(|it| it.number).collect();
    assert_eq!(added, [4, 5]);
    assert!(spaces.by_project(&"old".parse().unwrap()).is_none());
}

#[test]
fn fitting_makes_the_labels_again_because_they_change_when_another_project_has_the_name() {
    let mut spaces = spaces(&["api", "web"]);

    spaces.fit(&listed(&[
        ("api", "shop (/code/api)"),
        ("web", "shop (/code/web)"),
    ]));

    assert_eq!(
        labels(&spaces),
        [("api", "shop (/code/api)"), ("web", "shop (/code/web)")]
    );
    spaces.fit(&listed(&[("api", "shop"), ("web", "blog")]));
    assert_eq!(labels(&spaces), [("api", "shop"), ("web", "blog")]);
}

#[test]
fn fitting_takes_in_the_folder_of_a_project_that_was_relocated() {
    let mut spaces = spaces(&["api"]);
    for (git_dir, folder) in [
        ("/moved/api/.git", "/moved/api"),
        ("/bare/api.git", "/bare/api.git"),
    ] {
        let mut projects = listed(&[("api", "api")]);
        projects[0].0.git_dir = git_dir.into();
        spaces.fit(&projects);
        assert_eq!(spaces.shown().folder, std::path::Path::new(folder));
    }
}

#[test]
fn fitting_tells_when_the_shown_project_is_gone_and_shows_the_one_in_its_place() {
    let mut spaces = spaces(&["api", "web", "docs"]);
    spaces.show(&"web".parse().unwrap());

    let fitted = spaces.fit(&listed(&[("api", "api"), ("docs", "docs")]));

    assert!(fitted.shown_is_gone);
    assert_eq!(shown(&spaces), "docs");
    let fitted = spaces.fit(&listed(&[("api", "api")]));
    assert!(fitted.shown_is_gone);
    assert_eq!(shown(&spaces), "api");
    let fitted = spaces.fit(&[]);
    assert!(fitted.shown_is_gone && spaces.is_empty());
    assert!(spaces.shown().live.tasks().next().is_none());
}

#[test]
fn a_project_that_comes_before_the_shown_one_does_not_change_which_is_shown() {
    let mut spaces = spaces(&["web", "docs"]);
    spaces.show(&"docs".parse().unwrap());

    spaces.fit(&listed(&[("api", "api"), ("web", "web"), ("docs", "docs")]));

    assert_eq!(shown(&spaces), "docs");
    assert_eq!(spaces.position(), 2);
}

#[test]
fn the_first_project_that_is_added_is_shown() {
    let mut spaces = Spaces::new();

    let fitted = spaces.fit(&listed(&[("api", "api")]));

    assert_eq!(shown(&spaces), "api");
    assert_eq!(fitted.added.len(), 1);
}

#[test]
fn the_thread_of_a_space_is_told_when_the_space_goes_and_not_before() {
    let mut spaces = spaces(&["api", "web"]);
    let follow = |spaces: &Spaces, name: &str| {
        let space = spaces.by_project(&name.parse().unwrap());
        space.map(Space::to_follow).unwrap().gone
    };
    let (api, web) = (follow(&spaces, "api"), follow(&spaces, "web"));
    assert!(!api.load(Ordering::Acquire) && !web.load(Ordering::Acquire));

    spaces.fit(&listed(&[("api", "api")]));

    assert!(web.load(Ordering::Acquire));
    assert!(!api.load(Ordering::Acquire));
    // The same project, added again, is a new space with a flag of its own.
    let fitted = spaces.fit(&listed(&[("api", "api"), ("web", "web")]));
    let again = &fitted.added[0];
    assert!(!again.gone.load(Ordering::Acquire));
    assert!(web.load(Ordering::Acquire), "the old thread stays told");
    assert_eq!(again.number, 3);
}

#[test]
fn with_no_project_an_empty_space_stands_in_and_has_no_task() {
    let mut spaces = spaces(&["api"]);
    spaces.remove(&"api".parse().unwrap());

    assert_eq!(spaces.iter().count(), 0);
    assert!(spaces.shown().live.tasks().next().is_none());
    assert!(spaces.shown_mut().board().is_empty());
    assert_eq!(spaces.shown().selected, None);
}
