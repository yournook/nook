use super::PutOff;
use crate::pull_request::closing::samples::{sample_label, sample_not_dropped, sample_retry};
use crate::pull_request::{AppliedRule, CloseRule};

/// The rounds of 30 in which a drop that never works is tried.
#[test]
fn a_drop_that_fails_is_tried_less_and_less_often_until_it_is_forgotten() {
    let mut put_off = PutOff::default();
    let mut tried = Vec::new();
    for round in 0..30 {
        if let Some(times) = put_off.turn() {
            assert_eq!(times as usize, tried.len());
            tried.push(round);
            put_off.fail(sample_label(), "the disk is full");
        }
    }
    assert_eq!(tried, [0, 1, 3, 7, 15, 25]);

    put_off.forget_drop();
    assert_eq!(put_off.turn(), Some(0));
}

/// A person can work in the project for hours.
#[test]
fn a_drop_that_only_had_to_wait_is_tried_in_each_round_but_after_the_others() {
    let mut put_off = PutOff::default();
    for times in 0..30 {
        assert_eq!(put_off.turn(), Some(times));
        put_off.wait(sample_label(), "a push goes on");
    }
    let says = |put_off: &PutOff, why| put_off.why().unwrap().ends_with(why);
    assert!(says(&put_off, "tries again: a push goes on"));
    // That is no reason for a long pause after the first failure.
    put_off.fail(sample_label(), "the disk is full");
    assert_eq!(put_off.turn(), Some(31));
    assert!(says(&put_off, "tries again: the disk is full"));
}

#[test]
fn a_drop_for_the_issue_stays_put_off_while_the_issue_cannot_be_read() {
    let by_issue = sample_not_dropped().rule;
    assert!(matches!(by_issue.rule, CloseRule::IssueNotPlanned { .. }));
    for (rule, stays) in [(by_issue, true), (sample_label(), false)] {
        let mut put_off = PutOff::default();
        put_off.fail(rule.clone(), "the disk is full");
        put_off.may_be_asked_by_issue();
        assert_eq!(put_off.why().is_some(), stays, "{rule}");
        assert_eq!(put_off.asked.is_some(), stays, "{rule}");
    }
}

/// A planned start goes on, because the comment does not take the task away.
#[test]
fn only_a_drop_comes_before_what_nook_starts_by_itself() {
    for (rule, comes_first, what) in [
        (sample_label(), true, "drop the task"),
        (sample_retry(None), false, "do the task again"),
    ] {
        let mut put_off = PutOff::default();
        assert!(!put_off.comes_first());
        put_off.is_asked_by(&rule);
        assert_eq!(put_off.comes_first(), comes_first, "{rule}");
        put_off.wait(rule.clone(), "a push goes on");
        assert_eq!(put_off.comes_first(), comes_first, "{rule}");
        let says =
            format!("{rule}, but Nook could not {what} yet, and tries again: a push goes on");
        assert_eq!(put_off.why(), Some(says.as_str()));
    }
}

#[test]
fn a_drop_that_somebody_else_asks_for_begins_anew() {
    let mut put_off = PutOff::default();
    for _ in 0..3 {
        put_off.fail(sample_label(), "the disk is full");
    }
    put_off.is_asked_by(&sample_label());
    assert_eq!(put_off.turn(), None, "it is the same one");

    let other = AppliedRule {
        by: Some("noor".to_owned()),
        ..sample_label()
    };
    put_off.is_asked_by(&other);
    assert_eq!(put_off.why(), None);
    assert_eq!(put_off.turn(), Some(0));

    // GitHub can say it only right before the drop.
    put_off.fail(sample_label(), "the disk is full");
    put_off.wait(other, "a push goes on");
    assert_eq!(put_off.turn(), Some(1));
}
