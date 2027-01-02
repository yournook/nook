use nook_protocol::task::TaskState;

use super::{line_with, named_in};
use crate::fixtures::*;

#[test]
fn what_was_asked_comes_before_what_the_agent_said_and_what_is_missing_is_left_out() {
    let overview = task(1, TaskState::NeedsReview, "a note", 60);
    let run = |run, message: &str| crate::details::tests::said(run, Some(message), None);
    let runs = vec![
        run(1, "I changed auth.md first."),
        run(2, "auth.md is done."),
    ];
    let mut results = asked_in(results(&overview), runs);
    let named = named_in(&results.details, "docs/spec/auth.md");
    assert_eq!(named, [("The agent", "auth.md is done.".to_owned())]);

    results.details.asked = vec![asked_for("Limit it.\nSee docs/spec/auth.md, please", 1)];
    let named = named_in(&results.details, "docs/spec/auth.md");
    let asked = ("Asked", "See docs/spec/auth.md, please".to_owned());
    assert_eq!(named, [asked, ("The agent", "auth.md is done.".to_owned())]);
    assert_eq!(named_in(&results.details, "src/mail.rs"), []);
}

#[test]
fn a_long_line_begins_a_bit_before_the_name() {
    let line = |text: &str| line_with([text].into_iter(), "a.md").unwrap();
    assert_eq!(
        line("12345678901234567890a.md b"),
        "12345678901234567890a.md b"
    );
    assert_eq!(
        line("012345678901234567890a.md b"),
        "…12345678901234567890a.md b"
    );
}
