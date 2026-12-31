//! The list of projects with one that is stopped. They protect `docs/terminal-ui/projects.md`.

use std::time::Duration;

use nook_protocol::protocol::Response;
use nook_protocol::stop::{Stop, StoppedBy};

use super::window;
use crate::app::{App, Update};
use crate::fixtures::*;
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (132, 40);

/// Tells `app` that the project called `project` is stopped since so many hours, or is not.
fn tell_stop(app: &mut App, project: &str, hours: Option<u64>) {
    let number = app.spaces.by_project(&name(project)).unwrap().number;
    let stop = hours.map(|hours| Stop {
        by: StoppedBy::User,
        reason: None,
        at: now() - Duration::from_hours(hours),
    });
    app.daemon(number, Update::Message(Response::ProjectStop { stop }));
}

/// The rows of the list, without the line beside it, from the first project on.
fn listed(app: &mut App, rows: usize) -> Vec<String> {
    let screen = screen(app, SIZE);
    let rows = screen.lines().skip(4).take(rows);
    rows.map(|row| row.chars().take(21).collect::<String>())
        .map(|row| row.trim_end().to_owned())
        .collect()
}

#[test]
fn a_stopped_project_says_since_when_under_its_name_only_while_it_is_stopped() {
    let projects = ["a", "b"].map(|name| (name, name, Vec::new()));
    let mut app = projects_app(Scheme::Plain, &projects);
    let before = listed(&mut app, 5);
    assert_eq!(
        before,
        [
            "▌ 1 a",
            "▌   No open tasks",
            "",
            "  2 b",
            "    No open tasks"
        ]
    );
    for (hours, since) in [(1, "07:00"), (9, "Jan 14"), (15 * 24, "2026")] {
        tell_stop(&mut app, "a", Some(hours));
        let stopped = format!("▌   Stopped {since}");
        let expected = ["▌ 1 a ■", &stopped, "▌   No open tasks", "", "  2 b"];
        assert_eq!(listed(&mut app, 5), expected);
        // Each row of it is one of the project, and the next one begins below.
        let place = |app: &App, project| {
            let does = Does::Show(crate::project_group::Entry::Project(name(project)));
            app.hits.place(&does).unwrap()
        };
        assert_eq!((place(&app, "a").y, place(&app, "a").height), (4, 3));
        assert_eq!((place(&app, "b").y, place(&app, "b").height), (8, 2));
    }
    tell_stop(&mut app, "a", None);
    assert_eq!(listed(&mut app, 5), before);
}

#[test]
fn a_group_does_not_say_it_and_no_text_of_its_project_touches_the_line_beside_the_list() {
    let mut app = all_in_shop(&[("api", Vec::new()), ("web", Vec::new())]);
    tell_stop(&mut app, "web", Some(1));
    let rows = |app: &mut App| listed(app, 9)[4..].join("\n");
    let shown = listed(&mut app, 3).join("\n");
    assert!(!shown.contains("Stopped"), "{shown}");
    assert!(rows(&mut app).contains("\n▌      Stopped 07:00\n"));
    // A day has a column more, so it begins one before.
    tell_stop(&mut app, "web", Some(9));
    assert!(rows(&mut app).contains("\n▌     Stopped Jan 14\n"));
    app.spaces.fold(&"shop".parse().unwrap(), true);
    let shown = listed(&mut app, 9).join("\n");
    assert!(shown.contains('■') && !shown.contains("Stopped"), "{shown}");
}

#[test]
fn how_many_projects_are_out_of_view_is_never_written_over_a_project() {
    let projects = ["a", "b"].map(|name| (name, name, Vec::new()));
    let mut app = projects_app(Scheme::Plain, &projects);
    tell_stop(&mut app, "a", Some(1));
    let mut rows = |height: u16| -> Vec<String> {
        let screen = screen(&mut app, (SIZE.0, height));
        let rows = screen.lines().skip(4).take(usize::from(height) - 6);
        rows.map(|row| {
            row.chars()
                .take(21)
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
    };
    let project = ["▌ 1 a ■", "▌   Stopped 07:00", "▌   No open tasks"];
    assert_eq!(rows(9), project);
    let higher = rows(10);
    assert_eq!(higher[..3], project);
    assert!(higher[3].contains('1'), "{higher:?}");
}

/// Which of the projects with these `heights` are in view in `room` rows.
fn in_view(heights: &[u16], room: u16, shown: usize, scroll: usize) -> (usize, usize) {
    let window = window(heights, room, shown, scroll);
    (window.start, window.end)
}

#[test]
fn as_many_projects_are_in_view_as_fit_and_the_shown_one_is_always_there() {
    assert_eq!(in_view(&[], 0, 0, 3), (0, 0));
    // The last one needs no empty row after it, unless others are out of view.
    let four = [2; 4];
    assert_eq!(in_view(&four, 11, 0, 9), (0, 4));
    assert_eq!(in_view(&four, 10, 0, 0), (0, 3));
    assert_eq!(in_view(&four, 9, 0, 0), (0, 3));
    assert_eq!(in_view(&four, 8, 0, 0), (0, 2));
    // One that is stopped takes a row more.
    assert_eq!(in_view(&[3, 2, 2, 2], 11, 0, 0), (0, 3));
    assert_eq!(in_view(&[3, 2, 2, 2], 9, 0, 0), (0, 2));
    assert_eq!(in_view(&[2, 2, 2, 3], 9, 3, 0), (2, 4));
    // The list stays where it is if it can, and moves as little as it can.
    let ten = [2; 10];
    for (shown, scroll, expected) in [
        (4, 3, (3, 6)),
        (5, 3, (3, 6)),
        (6, 3, (4, 7)),
        (2, 3, (2, 5)),
        (9, 0, (7, 10)),
        (8, 99, (7, 10)),
    ] {
        assert_eq!(
            in_view(&ten, 9, shown, scroll),
            expected,
            "{shown}, {scroll}"
        );
    }
    // Without room, there is still one.
    assert_eq!(in_view(&four, 0, 2, 0), (2, 3));
    assert_eq!(in_view(&four, 2, 3, 0), (3, 4));
}
