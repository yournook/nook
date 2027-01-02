use serde_json::{Value, json};

use super::{Ended, ended};
use crate::records::pull_request::NotPassed;

/// Of `app`, for the workflow `of` with an ID, a name, an event, and the number of the run.
fn suite(app: &str, ended: Option<&str>, of: Option<(u64, &str, &str, u64)>) -> Value {
    let run = of.map(|(id, name, event, number)| {
        let workflow = json!({ "databaseId": id, "name": name });
        json!({ "event": event, "runNumber": number, "workflow": workflow })
    });
    json!({
        "status": if ended.is_some() { "COMPLETED" } else { "QUEUED" },
        "conclusion": ended,
        "app": { "slug": app },
        "workflowRun": run,
    })
}

fn run(ended: Option<&str>, of: (u64, &str, &str, u64)) -> Value {
    suite("github-actions", ended, Some(of))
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

const TESTS: (u64, &str, &str, u64) = (1, "Tests", "pull_request", 5);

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
        let lint = run(Some("SUCCESS"), (2, "Lint", "pull_request", 5));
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

#[test]
fn the_last_run_of_a_workflow_for_the_same_event_counts() {
    let cancelled = || run(Some("CANCELLED"), TESTS);
    let later = |id, event, ended| run(Some(ended), (id, "Tests", event, 6));
    let passed = later(1, "pull_request", "SUCCESS");
    // In any order.
    assert_eq!(of(&[cancelled(), passed.clone()], false), Ended::default());
    assert_eq!(of(&[passed, cancelled()], false), Ended::default());

    let bad = not_passed("Tests", "cancelled");
    for other in [
        later(2, "pull_request", "SUCCESS"),
        later(1, "push", "SUCCESS"),
        run(Some("SUCCESS"), (1, "Tests", "pull_request", 4)),
    ] {
        assert_eq!(of(&[cancelled(), other], false), bad);
    }
    let failed = later(1, "pull_request", "FAILURE");
    let again = of(&[cancelled(), failed], false);
    assert_eq!(again, not_passed("Tests", "failure"));
    // Nobody can tell which workflow it was.
    let mut unknown = cancelled();
    unknown["workflowRun"]["workflow"]["databaseId"] = Value::Null;
    assert_eq!(
        of(&[unknown, later(1, "pull_request", "SUCCESS")], false),
        bad
    );
}
