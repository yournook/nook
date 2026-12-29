use serde_json::json;

use super::*;

/// One with these issues of each project, each with its digest.
fn seen(under: FromIssues, all: &[(&str, &[(u64, &str)])]) -> Seen {
    let projects = all.iter().map(|(project, issues)| {
        let issues = issues.iter();
        let issues = issues.map(|(number, digest)| (*number, (*digest).to_owned()));
        (project.parse().unwrap(), issues.collect())
    });
    Seen {
        under,
        projects: projects.collect(),
    }
}

const ADD: FromIssues = FromIssues::Add;
const SUGGEST: FromIssues = FromIssues::Suggest;

/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn a_lead_knows_what_it_was_told_before_and_now_as_long_as_it_does_the_same_with_it() {
    let before: &[(&str, &[(u64, &str)])] =
        &[("app", &[(1, "a"), (2, "old")]), ("api", &[(1, "x")])];
    let now = || seen(ADD, &[("app", &[(2, "new"), (3, "c")])]);
    let both = seen(
        ADD,
        &[
            ("app", &[(1, "a"), (2, "new"), (3, "c")]),
            ("api", &[(1, "x")]),
        ],
    );
    assert_eq!(seen(ADD, before).and(now()), both);
    assert_eq!(seen(SUGGEST, before).and(now()), now());
    assert_eq!(Seen::default().and(now()), now());
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn only_what_is_still_there_stays_told_as_it_was() {
    let before: &[(&str, &[(u64, &str)])] =
        &[("app", &[(1, "a"), (2, "old")]), ("gone", &[(1, "x")])];
    let now = seen(
        ADD,
        &[("app", &[(2, "new"), (3, "c")]), ("api", &[(1, "x")])],
    );
    let left = seen(ADD, &[("app", &[(2, "old")]), ("api", &[])]);
    assert_eq!(seen(ADD, before).left_in(&now), left);
    let none = seen(ADD, &[("app", &[]), ("api", &[])]);
    assert_eq!(seen(SUGGEST, before).left_in(&now), none);
}

#[test]
fn what_is_forgotten_is_new_again_in_its_project() {
    let all: &[(&str, &[(u64, &str)])] = &[("app", &[(1, "a"), (2, "b")]), ("api", &[(1, "x")])];
    let mut told = seen(ADD, all);
    told.forget(&"app".parse().unwrap(), &[1, 9]);
    told.forget(&"web".parse().unwrap(), &[1]);
    let left = seen(ADD, &[("app", &[(2, "b")]), ("api", &[(1, "x")])]);
    assert_eq!(told, left);
}

#[test]
fn a_mark_that_nobody_understands_is_none() {
    let told = seen(ADD, &[("app", &[(1, "a")])]);
    assert_eq!(Seen::of(Some(json!(told))), told);
    assert_eq!(Seen::of(Some(json!("odd"))), Seen::default());
    assert_eq!(Seen::of(None), Seen::default());
}
