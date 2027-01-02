use super::StartedAt;
use crate::base::{StartedBase, StartedFrom};
use crate::task::TaskId;

#[test]
fn a_start_names_the_tasks_whose_changes_it_has_if_there_are_any() {
    let described = |contains: &[u64]| {
        let contains = contains.iter().map(|&id| TaskId::new(id).unwrap());
        let start = StartedAt {
            commit: "1f3c5a7d9b".to_owned(),
            contains: contains.collect(),
            base: None,
            first: None,
        };
        start.describe()
    };
    assert_eq!(described(&[]), None);
    let both = "1f3c5a7 with the changes of task 1, task 2";
    assert_eq!(described(&[1, 2]).as_deref(), Some(both));
}

/// Otherwise the sentence about the start would stand above a commit that came later.
#[test]
fn a_start_says_which_commit_was_the_first_if_newer_ones_were_taken_in() {
    let from = StartedFrom::GitHub {
        newer: 0,
        is_from_now: true,
    };
    let explained = |first: Option<&str>| {
        let start = StartedAt {
            commit: "later".to_owned(),
            contains: Vec::new(),
            base: Some(StartedBase {
                branch: "main".to_owned(),
                from: from.clone(),
            }),
            first: first.map(str::to_owned),
        };
        start.explain(None)
    };
    let says = "Started at main, which is the same on GitHub.";
    assert_eq!(explained(None), format!("{says}\n\nlater"));
    let since = "It has taken in newer commits since then. Its changes are those after this one:";
    assert_eq!(
        explained(Some("first")),
        format!("{says}\n\nfirst\n\n{since}\n\nlater")
    );
}
