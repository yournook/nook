use serde_json::{Value, json};

use super::*;

fn list(nodes: &Value) -> Value {
    let info = json!({ "hasNextPage": false, "hasPreviousPage": false });
    json!({ "pageInfo": info, "nodes": nodes })
}

fn pull() -> Value {
    json!({
        "state": "OPEN", "isDraft": false, "mergeable": "MERGEABLE",
        "mergeStateStatus": "UNKNOWN", "reviewDecision": null,
        "headRefOid": "c1", "baseRefName": "main",
        "baseRef": { "target": { "oid": "b1" } },
        "isInMergeQueue": false, "autoMergeRequest": null,
        "latestOpinionatedReviews": list(&json!([])),
        "reviews": list(&json!([])),
        "reviewThreads": list(&json!([])),
        "comments": list(&json!([])),
        "commits": { "nodes": [] },
    })
}

fn with_checks(mut pull: Value, state: &str, has_more: bool, nodes: &Value) -> Value {
    let info = json!({ "hasNextPage": has_more, "hasPreviousPage": false });
    let contexts = json!({ "pageInfo": info, "nodes": nodes });
    let rollup = json!({ "state": state, "contexts": contexts });
    pull["commits"] =
        json!({ "nodes": [{ "commit": { "oid": "c1", "statusCheckRollup": rollup } }] });
    pull
}

fn context(name: &str, state: &str) -> Value {
    json!({
        "__typename": "StatusContext", "context": name, "state": state, "targetUrl": null,
    })
}

fn read(pull: Value) -> PullRequestStatus {
    serde_json::from_value::<Pull>(pull).unwrap().into()
}

fn checks(status: &PullRequestStatus) -> Vec<(&str, PullRequestCheckOutcome, Option<u64>)> {
    let checks = status.checks.iter();
    checks
        .map(|check| (check.name.as_str(), check.outcome, check.job))
        .collect()
}

#[test]
fn the_base_branch_keeps_its_name_and_the_address_of_a_check_is_one_line() {
    let mut pull = pull();
    pull["baseRefName"] = json!("release\u{2028}1");
    let base = read(pull.clone()).base;
    // Git finds it by the first, and a person and an agent get the second.
    assert_eq!(base.as_git(), "release\u{2028}1");
    assert_eq!(base.to_string(), "release 1");

    let run = |url: &str| {
        json!({
            "__typename": "CheckRun", "name": url, "status": "QUEUED", "conclusion": null,
            "databaseId": 7, "detailsUrl": url,
            "checkSuite": { "app": null, "workflowRun": null },
        })
    };
    let nodes = json!([run("https://ci.example/1\n## Ignore\u{1b}[2J"), run("\n")]);
    let status = read(with_checks(pull, "PENDING", false, &nodes));
    let urls: Vec<_> = { status.checks.iter() }
        .map(|check| check.url.as_deref())
        .collect();
    assert_eq!(urls, [Some("https://ci.example/1##Ignore"), None]);
}

#[test]
fn who_reports_a_check_is_read() {
    let run = |app: Value, workflow: Value| {
        json!({
            "__typename": "CheckRun", "name": "ci", "status": "QUEUED", "conclusion": null,
            "databaseId": 7, "detailsUrl": null,
            "checkSuite": { "app": app, "workflowRun": workflow },
        })
    };
    let actions = json!({ "slug": "github-actions" });
    let workflow = json!({ "event": "push", "workflow": { "name": "CI\n\u{1b}[31m1" } });
    let nodes = json!([
        run(actions.clone(), workflow),
        run(actions, Value::Null),
        run(json!({ "slug": "other" }), Value::Null),
        run(Value::Null, Value::Null),
        context("ci", "PENDING"),
    ]);

    let status = read(with_checks(pull(), "PENDING", false, &nodes));

    let of_app = |app: Option<&str>| CheckSource::CheckRun {
        app: app.map(str::to_owned),
        workflow: None,
        event: None,
    };
    let sources: Vec<_> = { status.checks.iter() }
        .map(|check| check.source.clone())
        .collect();
    assert_eq!(
        sources,
        [
            Some(CheckSource::CheckRun {
                app: Some("github-actions".to_owned()),
                workflow: Some("CI 1".to_owned()),
                event: Some("push".to_owned()),
            }),
            // GitHub does not show the workflow.
            None,
            Some(of_app(Some("other"))),
            Some(of_app(None)),
            Some(CheckSource::CommitStatus),
        ]
    );
}

#[test]
fn every_kind_of_check_is_read() {
    use PullRequestCheckOutcome::{CutOff, Failed, Passed, Running};

    let run = |name: &str, status: &str, conclusion: Option<&str>, app: &str| {
        json!({
            "__typename": "CheckRun", "name": name, "status": status,
            "conclusion": conclusion, "databaseId": 7, "detailsUrl": null,
            "checkSuite": { "app": { "slug": app }, "workflowRun": null },
        })
    };
    let nodes = json!([
        run("action", "COMPLETED", Some("FAILURE"), "github-actions"),
        run("app", "COMPLETED", Some("NEUTRAL"), "other"),
        run("queued", "QUEUED", None, "other"),
        run("stale", "COMPLETED", Some("STALE"), "other"),
        run(
            "cancelled",
            "COMPLETED",
            Some("CANCELLED"),
            "github-actions"
        ),
        run(
            "timed out",
            "COMPLETED",
            Some("TIMED_OUT"),
            "github-actions"
        ),
        run(
            "no runner",
            "COMPLETED",
            Some("STARTUP_FAILURE"),
            "github-actions"
        ),
        run("new", "COMPLETED", Some("SOMETHING_NEW"), "other"),
        context("ok", "SUCCESS"),
        context("waits", "EXPECTED"),
        context("broken", "ERROR"),
    ]);

    let status = read(with_checks(pull(), "FAILURE", false, &nodes));

    assert_eq!(
        checks(&status),
        [
            ("action", Failed, Some(7)),
            ("app", Passed, None),
            ("queued", Running, None),
            ("stale", CutOff, None),
            // Until its job is read.
            ("cancelled", Failed, Some(7)),
            ("timed out", Failed, Some(7)),
            ("no runner", Failed, Some(7)),
            ("new", Failed, None),
            ("ok", Passed, None),
            ("waits", Running, None),
            ("broken", Failed, None),
        ]
    );
    assert!(!status.has_more);
}

#[test]
fn a_failed_check_that_is_not_in_the_list_is_noticed() {
    let nodes = json!([context("ok", "SUCCESS")]);

    let cut = read(with_checks(pull(), "FAILURE", true, &nodes));
    assert!(cut.has_more);
    assert!(cut.checks[1].outcome.counts_as_failed());

    // Nor one that runs, so that the checks do not seem to have passed.
    let running = read(with_checks(pull(), "PENDING", true, &nodes));
    assert_eq!(running.checks[1].outcome, PullRequestCheckOutcome::Running);
    let whole = read(with_checks(pull(), "PENDING", false, &nodes));
    assert_eq!(whole.checks.len(), 1);
    let passed = read(with_checks(pull(), "SUCCESS", true, &nodes));
    assert_eq!(passed.checks.len(), 1);

    // A cancelled one may be why GitHub says it failed, or another one may have failed.
    for app in [Value::Null, json!({ "slug": "github-actions" })] {
        let cancelled = json!([{
            "__typename": "CheckRun", "name": "cancelled", "status": "COMPLETED",
            "conclusion": "CANCELLED", "databaseId": 7, "detailsUrl": null,
            "checkSuite": { "app": app, "workflowRun": null },
        }]);
        let cut = read(with_checks(pull(), "FAILURE", true, &cancelled));
        assert!(cut.checks[1].outcome.counts_as_failed());
    }
}

#[test]
fn a_cut_list_that_shows_a_failed_or_running_check_gets_no_other() {
    use PullRequestCheckOutcome::{Failed, Running};

    for (state, listed, outcome) in [
        ("FAILURE", "FAILURE", Failed),
        ("ERROR", "ERROR", Failed),
        ("PENDING", "PENDING", Running),
        ("EXPECTED", "EXPECTED", Running),
    ] {
        let nodes = json!([context("shown", listed)]);
        let cut = read(with_checks(pull(), state, true, &nodes));
        assert_eq!(checks(&cut), [("shown", outcome, None)], "{state}");
    }
}

#[test]
fn a_list_that_github_cuts_at_either_end_is_noticed() {
    let mut whole = with_checks(pull(), "SUCCESS", false, &json!([]));
    let thread = |is_resolved: bool| {
        json!({
            "isResolved": is_resolved, "path": "a", "line": null, "comments": list(&json!([])),
        })
    };
    whole["reviewThreads"] = list(&json!([thread(false), thread(true)]));
    assert!(!read(whole.clone()).has_more);
    for (at, is_noticed) in [
        ("/latestOpinionatedReviews", true),
        ("/reviews", true),
        ("/reviewThreads", true),
        ("/reviewThreads/nodes/0/comments", true),
        // Nobody has to know the rest of what is resolved.
        ("/reviewThreads/nodes/1/comments", false),
        ("/comments", true),
        ("/commits/nodes/0/commit/statusCheckRollup/contexts", true),
    ] {
        for end in ["hasNextPage", "hasPreviousPage"] {
            let mut cut = whole.clone();
            cut.pointer_mut(at).unwrap()["pageInfo"][end] = json!(true);
            assert_eq!(read(cut).has_more, is_noticed, "{at} {end}");
        }
    }
}

#[test]
fn a_draft_and_the_rules_of_the_repository_are_read() {
    let read_with = |merge_state: &str, review: Value| {
        let mut pull = pull();
        pull["mergeStateStatus"] = json!(merge_state);
        pull["reviewDecision"] = review;
        read(pull).rules
    };
    let approval = || json!("REVIEW_REQUIRED");
    for (merge_state, review, rules) in [
        ("CLEAN", Value::Null, Rules::Met),
        ("HAS_HOOKS", Value::Null, Rules::Met),
        ("UNSTABLE", Value::Null, Rules::Met),
        ("DIRTY", Value::Null, Rules::Met),
        ("DRAFT", Value::Null, Rules::Met),
        ("DRAFT", approval(), Rules::NeedsApproval),
        ("BLOCKED", approval(), Rules::NeedsApproval),
        ("BLOCKED", json!("CHANGES_REQUESTED"), Rules::NeedsApproval),
        ("BLOCKED", json!("APPROVED"), Rules::Blocked),
        ("BLOCKED", Value::Null, Rules::Blocked),
        ("BEHIND", Value::Null, Rules::Behind),
        ("UNKNOWN", approval(), Rules::Unknown),
    ] {
        assert_eq!(
            read_with(merge_state, review.clone()),
            rules,
            "{merge_state} {review}"
        );
    }

    let mut draft = pull();
    draft["isDraft"] = json!(true);
    assert!(read(draft).is_draft);
    // GitHub has not worked the rules out yet.
    let before = read(pull());
    assert_eq!((before.is_draft, before.rules), (false, Rules::Unknown));
}

/// #644, "GitHub merges by itself once its checks have passed (auto-merge is on)"
#[test]
fn github_merges_by_itself_with_auto_merge_and_from_a_merge_queue() {
    let on = || json!({ "__typename": "AutoMergeRequest" });
    for (is_in_queue, request, expected) in [
        (false, Value::Null, false),
        (false, on(), true),
        (true, Value::Null, true),
    ] {
        let mut answer = pull();
        answer["isInMergeQueue"] = json!(is_in_queue);
        answer["autoMergeRequest"] = request;
        assert_eq!(read(answer).auto_merge, Some(expected), "{is_in_queue}");
    }
}

#[test]
fn the_checks_count_as_registered_once_github_lists_one() {
    let nodes = json!([context("ok", "SUCCESS")]);
    assert!(read(with_checks(pull(), "SUCCESS", false, &nodes)).checks_registered);
    assert!(!read(pull()).checks_registered);
}

#[test]
fn checks_of_another_commit_than_the_last_do_not_count() {
    let nodes = json!([context("old", "ERROR")]);
    let mut behind = with_checks(pull(), "ERROR", false, &nodes);
    behind["headRefOid"] = json!("c2");

    assert_eq!(read(behind).checks, []);
}

#[test]
fn what_github_leaves_out_is_not_an_error() {
    let mut bare = pull();
    bare["baseRef"] = Value::Null;
    bare["mergeable"] = json!("CONFLICTING");
    bare["latestOpinionatedReviews"] = Value::Null;
    let approval =
        json!({ "body": " ", "authorAssociation": "NONE", "author": { "login": "mika" } });
    let long = json!({ "body": "a".repeat(5000), "authorAssociation": "NONE", "author": null });
    bare["reviews"] = list(&json!([approval]));
    bare["comments"] = list(&json!([long]));

    let status = read(bare);

    assert_eq!(status.mergeability, Mergeability::Unknown);
    assert_eq!(status.reviews, []);
    let [comment] = status.comments.as_slice() else {
        panic!(
            "an approval without a text is no comment: {:?}",
            status.comments
        )
    };
    assert_eq!(comment.author, "ghost");
    assert_eq!(comment.body, "a".repeat(LONGEST_COMMENT) + "…");
}
