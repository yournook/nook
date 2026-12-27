use PullRequestCheckOutcome::{Failed, Passed};

use super::*;
use crate::pull_request::PullRequestCheckOutcome;

fn check(name: &str, job: Option<u64>, outcome: PullRequestCheckOutcome) -> PullRequestCheck {
    PullRequestCheck {
        name: name.to_owned(),
        alike: None,
        outcome,
        url: None,
        job,
        log: None,
        job_end: None,
    }
}

/// What `tell_apart` makes of checks with these names and jobs.
fn told(checks: &[(&str, Option<u64>)]) -> Vec<(String, Option<String>)> {
    let mut checks: Vec<_> = { checks.iter() }
        .map(|&(name, job)| check(name, job, Passed))
        .collect();
    tell_apart(&mut checks);
    checks
        .into_iter()
        .map(|check| (check.name, check.alike))
        .collect()
}

#[test]
fn only_checks_of_the_same_name_get_their_job_into_it() {
    let alone = |name: &str| (name.to_owned(), None);
    let one_of = |name: &str, alike: &str| (name.to_owned(), Some(alike.to_owned()));
    assert_eq!(
        told(&[("test", Some(1)), ("lint", Some(2)), ("test", Some(3))]),
        [
            one_of("test (job 1)", "test"),
            alone("lint"),
            one_of("test (job 3)", "test"),
        ]
    );
    assert_eq!(
        told(&[("ci", None), ("ci", None), ("ci", Some(4)), ("ci", None)]),
        [
            one_of("ci (no job)", "ci"),
            one_of("ci (no job, 2)", "ci"),
            one_of("ci (job 4)", "ci"),
            one_of("ci (no job, 3)", "ci"),
        ]
    );
}

#[test]
fn a_check_that_is_named_as_another_one_is_told_apart_keeps_its_name() {
    let names: Vec<String> = told(&[
        ("test", Some(1)),
        ("test (job 1)", Some(2)),
        ("test (job 1, 2)", Some(3)),
        ("test", Some(4)),
    ])
    .into_iter()
    .map(|(name, _)| name)
    .collect();
    assert_eq!(
        names,
        [
            "test (job 1, 3)",
            "test (job 1)",
            "test (job 1, 2)",
            "test (job 4)",
        ]
    );
}

#[test]
fn a_long_name_is_cut_so_that_the_job_still_fits() {
    // The cut for the job 1 falls right after the blank.
    let long = format!("{} {}", "a".repeat(191), "b".repeat(8));
    let names = told(&[(&long, Some(1)), (&long, Some(38_012_345_678))]);
    assert_eq!(names[0].0, format!("{} (job 1)", "a".repeat(191)));
    assert_eq!(names[1].0, format!("{} (job 38012345678)", "a".repeat(182)));
    for (name, alike) in names {
        assert!(name.chars().count() <= 200, "{name}");
        assert_eq!(alike.as_deref(), Some(long.as_str()));
    }
}

#[test]
fn checks_are_told_apart_anew_after_one_was_added_or_left_out() {
    let mut checks = vec![
        check("test", Some(1), Failed),
        check("test", Some(2), Passed),
    ];
    tell_apart(&mut checks);
    let told = checks.clone();
    tell_apart(&mut checks);
    assert_eq!(checks, told);
    checks.pop();
    tell_apart(&mut checks);
    assert_eq!(checks, [check("test", Some(1), Failed)]);
}

#[test]
fn a_check_follows_one_of_its_name_with_its_job_or_whose_place_it_took() {
    let mut now = check("test (job 2)", Some(2), Passed);
    now.alike = Some("test".to_owned());
    let follows = |known: &PullRequestCheck, stayed: &[Option<u64>]| now.follows(known, stayed);

    // Its own job, which stayed.
    assert!(follows(&check("test", Some(2), Failed), &[Some(2)]));
    // The job 1 is gone and the job 2 is new.
    assert!(follows(&check("test", Some(1), Failed), &[]));
    // The job 3 is still there, beside this one.
    assert!(!follows(&check("test", Some(3), Failed), &[Some(3)]));
    // This one was there before, so it did not take the place of the job 1.
    assert!(!follows(&check("test", Some(1), Failed), &[Some(2)]));
    // Another name, also if the job is gone.
    assert!(!follows(&check("lint", Some(1), Failed), &[]));
}
