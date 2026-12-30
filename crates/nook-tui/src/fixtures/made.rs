//! What the setup made and Git does not ignore.

use nook_protocol::config::OnFail;
use nook_protocol::event::MadeEntry;
use nook_protocol::task::Task;

use super::*;
use crate::app::App;
use crate::fixtures::operations::go_down_to;
use crate::reader::Results;
use crate::theme::Scheme;

/// Task 11 of [`like_the_design`], which passed. Its setup made a directory, another one of
/// which Nook did not record every file, and a file whose name tries to control the terminal.
fn with_made_by_setup() -> (Task, Results) {
    let (mut tasks, _) = like_the_design();
    let overview = by_id(&mut tasks, 11).clone();
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    let made = |ignore: &str, as_a_whole| MadeEntry {
        ignore: ignore.to_owned(),
        as_a_whole,
    };
    results.details.made_by_setup = vec![
        made("/mailer.egg-info/", false),
        made("/node_modules/", true),
        made("/odd\u{1b}[31mname", false),
    ];
    (overview, results)
}

/// The screen of [`with_made_by_setup`], by the name of the picture.
fn made_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let (overview, results) = with_made_by_setup();
    let mut app = beside_the_design(scheme, size, overview);
    open(&mut app, results, &text_like_the_design);
    go_down_to(&mut app, "what the setup made and Git does not ignore");
    vec![("details-made-by-setup", app)]
}

#[test]
fn what_the_setup_made_is_in_the_details() {
    crate::golden::golden_screens(made_screens);
}
