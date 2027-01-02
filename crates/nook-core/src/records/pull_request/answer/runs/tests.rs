use serde_json::{Value, json};

use super::{Ended, ended};
use crate::records::pull_request::NotPassed;

fn suite(app: &str, ended: Option<&str>, workflow: Option<&str>) -> Value {
    json!({
        "status": if ended.is_some() { "COMPLETED" } else { "QUEUED" },
        "conclusion": ended,
        "app": { "slug": app },
        "workflowRun": workflow.map(|name| json!({ "workflow": { "name": name } })),
    })
}

fn run(ended: Option<&str>, workflow: &str) -> Value {
    suite("github-actions", ended, Some(workflow))
}

fn of(suites: &[Value], is_cut: bool) -> Ended {
    let info = json!({ "hasNextPage": is_cut, "hasPreviousPage": false });
    let suites = json!({ "pageInfo": info, "nodes": suites });
    let nodes = json!({ "nodes": [{ "commit": { "oid": "c1", "checkSuites": suites } }] });
    ended(serde_json::from_value(nodes).unwrap(), "c1")
}

fn not_passed(workflow: &str, ended: &str) -> Ended {
    Ended {
        has_open: false,
        not_passed: Some(NotPassed {
            workflow: Some(workflow.to_owned()),
            ended: Some(ended.to_owned()),
        }),
    }
}

const TESTS: &str = "Tests";

#[test]
fn only_three_ends_of_a_run_are_good_and_every_other_one_is_named() {
    for good in ["SUCCESS", "NEUTRAL", "SKIPPED"] {
        assert_eq!(of(&[run(Some(good), TESTS)], false), Ended::default());
    }
    for (bad, said) in [
        ("CANCELLED", "cancelled"),
        ("STARTUP_FAILURE", "startup failure"),
        ("ACTION_REQUIRED", "action required"),
        ("FAILURE", "failure"),
        ("TIMED_OUT", "timed out"),
        ("STALE", "stale"),
        ("WHAT_COMES_NEXT", "what comes next"),
    ] {
        let lint = run(Some("SUCCESS"), "Lint");
        let runs = [lint, run(Some(bad), TESTS)];
        assert_eq!(of(&runs, false), not_passed("Tests", said));
    }
    let mut silent = run(Some("SUCCESS"), TESTS);
    silent["conclusion"] = Value::Null;
    let ended = of(&[silent], false).not_passed.unwrap();
    assert_eq!(ended.ended, None);
}

#[test]
fn a_run_that_has_not_ended_and_a_list_that_is_cut_are_open() {
    let open = Ended {
        has_open: true,
        not_passed: None,
    };
    assert_eq!(of(&[run(None, TESTS)], false), open);
    assert_eq!(of(&[run(Some("SUCCESS"), TESTS)], true), open);
    let missing = json!({ "nodes": [{ "commit": { "oid": "c1", "checkSuites": null } }] });
    let of_other = |oid: &str| ended(serde_json::from_value(missing.clone()).unwrap(), oid);
    assert_eq!(of_other("c1"), open);
    assert_eq!(of_other("c2"), open);
}

/// Claude has one that is queued for ever on every commit, and never a check.
#[test]
fn a_run_of_another_app_says_nothing() {
    let claude = suite("claude", None, None);
    let failed = suite("other", Some("FAILURE"), None);
    let runs = [claude, failed, run(Some("SUCCESS"), TESTS)];
    assert_eq!(of(&runs, false), Ended::default());
}

/// The later one can have left out the tests, for example because somebody only added a label.
#[test]
fn a_later_run_of_the_same_workflow_does_not_replace_one_that_ended_badly() {
    let bad = not_passed("Tests", "cancelled");
    for later in ["SUCCESS", "SKIPPED"] {
        let runs = [run(Some("CANCELLED"), TESTS), run(Some(later), TESTS)];
        assert_eq!(of(&runs, false), bad);
        // In any order.
        let [first, second] = runs;
        assert_eq!(of(&[second, first], false), bad);
    }
}
