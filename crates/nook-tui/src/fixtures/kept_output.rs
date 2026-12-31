//! What Nook took out of a worktree and does not delete, in the details of its task.

use std::path::PathBuf;

use nook_protocol::config::OnFail;

use super::*;
use crate::app::App;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);

/// Opens the details of a task that passed, of which Nook keeps output at these `places`.
fn open_with(app: &mut App, places: &[&str]) -> String {
    let (mut tasks, _) = like_the_design();
    let overview = by_id(&mut tasks, 11).clone();
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    results.details.kept_output = places.iter().map(PathBuf::from).collect();
    put(app, overview);
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(app, SIZE.0, SIZE.1);
    open(app, results, &text_like_the_design);
    press_keys(app, "gg");
    text(&render(app, SIZE.0, SIZE.1))
}

#[test]
fn the_details_name_what_nook_keeps_as_long_as_it_is_there() {
    let mut app = app(Scheme::Plain, like_the_design().0);
    let title = "Taken out of the worktree and kept";
    let before = open_with(&mut app, &[]);
    assert!(!before.contains(title), "{before}");

    let screen = open_with(&mut app, &["/t/7.kept/1", "/t/7.kept/2"]);
    assert!(screen.contains(title), "{screen}");
    let is_row = |row: &str| row.contains(" /t/7.kept/1 ") && row.contains(" 2 ");
    assert!(screen.lines().any(is_row), "{screen}");

    let after = open_with(&mut app, &[]);
    assert!(!after.contains(title), "{after}");
}

#[test]
fn what_nook_keeps_is_shown_with_each_place_and_what_to_do() {
    let mut app = app(Scheme::Plain, like_the_design().0);
    // A program can have made a name with a line break in it.
    open_with(&mut app, &["/t/7.kept/1", "/t/7\n.kept/2"]);
    // It is right below what was asked.
    press_keys(&mut app, "j");
    let screen = text(&render(&mut app, SIZE.0, SIZE.1));
    let title = "What nook took out of the worktree and kept";
    for says in [title, "/t/7.kept/1", ".kept/2", "nook never does."] {
        assert!(screen.contains(says), "{says}: {screen}");
    }
}
