//! Branches that somebody pulled while a task ran.

use nook_protocol::config::OnFail;
use nook_protocol::event::RefChange;
use nook_protocol::task::Task;

use super::*;
use crate::app::App;
use crate::fixtures::operations::go_down_to;
use crate::reader::Results;
use crate::theme::Scheme;

/// Task 11 of [`like_the_design`], which passed although somebody pulled `main` meanwhile.
fn with_a_pulled_branch() -> (Task, Results) {
    let (mut tasks, _) = like_the_design();
    let overview = by_id(&mut tasks, 11).clone();
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    results.details.pulled = vec![RefChange {
        name: "refs/heads/main".to_owned(),
        old: Some("ba5e".to_owned()),
        new: Some("c0ffee".to_owned()),
    }];
    (overview, results)
}

/// The screen of [`with_a_pulled_branch`], by the name of the picture.
fn pulled_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let (overview, results) = with_a_pulled_branch();
    let mut app = beside_the_design(scheme, size, overview);
    open(&mut app, results, &text_like_the_design);
    go_down_to(&mut app, "main was pulled");
    vec![("details-pulled", app)]
}

#[test]
fn a_branch_that_was_pulled_is_in_the_details() {
    crate::golden::golden_screens(pulled_screens);
}
