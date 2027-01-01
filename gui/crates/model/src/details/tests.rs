use nook_protocol::commits::TaskCommit;
use nook_protocol::protocol::Response;
use nook_protocol::protocol::samples::status::all;
use nook_protocol::task::TaskState;
use nook_protocol::task::samples::task;

use super::{Look, sections};
use crate::card::Mark;

#[test]
fn what_is_known_is_listed_with_what_to_show_of_it() {
    let mut details = all()
        .responses
        .into_iter()
        .find_map(|response| match response {
            Response::TaskDetails(details) => Some(*details),
            _ => None,
        })
        .unwrap();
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
