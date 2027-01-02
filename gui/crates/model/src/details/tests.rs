use nook_protocol::commits::TaskCommit;
use nook_protocol::protocol::Response;
use nook_protocol::protocol::samples::status::all;
use nook_protocol::pull_request::merger::samples::{sample_hold_of_gate, sample_task_to_merge};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::TaskState;
use nook_protocol::task::samples::task;

use super::{Look, beyond_title, sections};
use crate::card::Mark;

fn details() -> TaskDetails {
    let mut responses = all().responses.into_iter();
    let found = responses.find_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    found.unwrap()
}

#[test]
fn the_pull_request_says_who_merges_it() {
    let mut details = details();
    let task = sample_task_to_merge([sample_hold_of_gate()]);
    details.task.merge.merger = task.merger();
    details.task.state = task.state;
    details.commit.clone_from(&task.commit);
    details.pull_request.clone_from(&task.pull_request);
    details
        .pull_request_status
        .clone_from(&task.pull_request_status);
    let sections = sections(&task, &details, &[]);
    let texts = { sections.iter() }.flat_map(|section| &section.items);
    let mut texts = texts.filter_map(|item| match &item.look {
        Look::Text(text) => Some(text),
        _ => None,
    });
    let says = "\nMerge: You merge it, because files changed after a gate was \
                interrupted (src/plan.rs, src/invoice.rs and 1 more)\n";
    assert!(texts.any(|text| text.contains(says)), "{sections:#?}");
}

#[test]
fn what_is_known_is_listed_with_what_to_show_of_it() {
    let mut details = details();
    details.task.needs_you = None;
    let commit = TaskCommit {
        hash: "0123456789abcdef".to_owned(),
        message: "Fix\u{1b}[31m it\n\nmore".to_owned(),
    };
    let sections = sections(&task(TaskState::Passed), &details, &[commit]);
    let find = |title: &str| {
        let found = sections.iter().find(|section| section.title == title);
        found.unwrap_or_else(|| panic!("{title} is in {sections:#?}"))
    };

    let commits = find("Commits");
    assert!(!commits.items[0].name.contains('\u{1b}'));
    let hash = "0123456789abcdef".to_owned();
    assert_eq!(commits.items[0].look, Look::Commit { hash });

    let is_file = |look: &Look| matches!(look, Look::File { .. });
    let files = find("Changes")
        .items
        .iter()
        .filter(|item| is_file(&item.look));
    assert_eq!(files.count(), details.diff.as_ref().unwrap().files.len());

    let gates = find("Gates");
    let marks = gates.items.iter().filter_map(|item| item.mark);
    let failed = marks.filter(|(mark, _)| *mark == Mark::Bad).count();
    let run = details.checked_run();
    let checks = details.checks.iter().filter(|check| check.run == run);
    let is_bad = |check: &&nook_protocol::status::CheckReport| {
        check.result.outcome != nook_protocol::event::CheckOutcome::Passed
    };
    assert_eq!(failed, checks.filter(is_bad).count());

    // What is seldom needed is after everything else.
    let is_seldom: Vec<bool> = sections.iter().map(|it| it.is_seldom).collect();
    assert!(is_seldom.is_sorted(), "{is_seldom:?}");
}

#[test]
fn what_was_asked_does_not_repeat_the_title() {
    let more = |asked| beyond_title(asked, "Add a limit");
    assert_eq!(more("Add a limit"), None);
    assert_eq!(more("\nAdd a limit  \n\n"), None);
    assert_eq!(
        more("Add a limit\n\nAfter 5 times."),
        Some("After 5 times.")
    );
    // The title of an issue, or a title that was cut, is not what the person wrote.
    assert_eq!(more("Add a limit of 5"), Some("Add a limit of 5"));
}
