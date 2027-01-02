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
        "isMergeQueueEnabled": false, "mergeQueueEntry": null,
        "timelineItems": { "nodes": [] },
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
            "checkSuite": { "status": "QUEUED", "app": null },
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
fn every_kind_of_check_is_read() {
    use PullRequestCheckOutcome::{Failed, Passed, Running};

    let run = |name: &str, status: &str, conclusion: Option<&str>, app: &str| {
        json!({
            "__typename": "CheckRun", "name": name, "status": status,
            "conclusion": conclusion, "databaseId": 7, "detailsUrl": null,
            "checkSuite": { "status": "COMPLETED", "app": { "slug": app } },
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
            ("stale", Failed, None),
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
    assert!(!status.has_checks_to_come);
    let proofs = status.checks.iter().filter(|check| !check.proves_nothing);
    assert_eq!(proofs.map(|check| &check.name).collect::<Vec<_>>(), ["ok"]);
}

#[test]
fn a_run_that_goes_on_can_bring_more_checks_than_are_in_the_list() {
    let run_of = |app: &str, conclusion: &str, suite: &str| {
        json!({
            "__typename": "CheckRun", "name": "first", "status": "COMPLETED",
            "conclusion": conclusion, "databaseId": 7, "detailsUrl": null,
            "checkSuite": { "status": suite, "app": { "slug": app } },
        })
    };
    let run = |conclusion: &str, suite: &str| run_of("github-actions", conclusion, suite);
    let read = |nodes: &Value| read(with_checks(pull(), "SUCCESS", false, nodes));

    let goes_on = read(&json!([
        run("SUCCESS", "IN_PROGRESS"),
        run("SKIPPED", "COMPLETED")
    ]));
    assert!(goes_on.has_checks_to_come && goes_on.has_open_suite);
    let proves: Vec<_> = { goes_on.checks.iter() }
        .map(|check| !check.proves_nothing)
        .collect();
    assert_eq!(proves, [true, false]);

    let ended = read(&json!([run("SUCCESS", "COMPLETED")]));
    assert!(!ended.has_checks_to_come && !ended.has_open_suite);

    // Many an app never says that it has ended.
    let other = read(&json!([
        run("SUCCESS", "COMPLETED"),
        run_of("other", "SUCCESS", "QUEUED")
    ]));
    assert!(!other.has_checks_to_come && other.has_open_suite);
}

/// A person sees on GitHub what it says, and for Nook, nobody looks.
#[test]
fn what_github_says_about_all_checks_together_counts_if_nook_merges() {
    let nodes = json!([context("ok", "SUCCESS")]);
    let known = |state: &str, merge_state: &str| {
        let mut pull = with_checks(pull(), state, false, &nodes);
        pull["mergeStateStatus"] = json!(merge_state);
        pull["suites"] = json!({ "nodes": [
            { "commit": { "oid": "c1", "checkSuites": list(&json!([])) } },
        ] });
        pull["project"] =
            json!({ "defaultBranchRef": { "name": "trunk", "target": { "oid": "d1" } } });
        let mut pull: Pull = serde_json::from_value(pull).unwrap();
        let (is_open, known) = pull.if_nook_merges().unwrap();
        let branch = known.default_branch.unwrap();
        assert_eq!(
            (branch.name.as_str(), branch.commit.as_str()),
            ("trunk", "d1")
        );
        (is_open, known.not_passed.and_then(|it| it.ended))
    };
    assert_eq!(known("SUCCESS", "CLEAN"), (false, None));
    assert_eq!(known("PENDING", "CLEAN"), (true, None));
    assert_eq!(known("EXPECTED", "BLOCKED"), (true, None));
    for (state, merge_state, said) in [
        ("FAILURE", "CLEAN", "failure"),
        ("ERROR", "CLEAN", "error"),
        ("SOMETHING_NEW", "CLEAN", "something new"),
        ("SUCCESS", "UNSTABLE", "unstable"),
    ] {
        assert_eq!(known(state, merge_state), (false, Some(said.to_owned())));
    }
}

#[test]
fn a_failed_check_that_is_not_in_the_list_is_noticed() {
    let nodes = json!([context("ok", "SUCCESS")]);

    let cut = read(with_checks(pull(), "FAILURE", true, &nodes));
    assert!(cut.has_more);
    assert_eq!(cut.checks[1].outcome, PullRequestCheckOutcome::Failed);

    // The checks must not seem to have passed.
    let running = read(with_checks(pull(), "PENDING", true, &nodes));
    assert_eq!(running.checks[1].outcome, PullRequestCheckOutcome::Running);
    let whole = read(with_checks(pull(), "PENDING", false, &nodes));
    assert_eq!(whole.checks.len(), 1);
    let passed = read(with_checks(pull(), "SUCCESS", true, &nodes));
    assert_eq!(passed.checks.len(), 1);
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
fn the_merge_queue_says_whether_it_has_the_pull_request_or_took_it_out() {
    let said = |is_enabled: bool, entry: Value, reason: Value| {
        let mut pull = pull();
        pull["isMergeQueueEnabled"] = json!(is_enabled);
        pull["mergeQueueEntry"] = entry;
        pull["timelineItems"] = json!({ "nodes": [{ "id": "e1", "reason": reason }] });
        read(pull).merge_queue
    };
    let commit = || "c1".to_owned();
    let taken_out = |reason: Option<&str>| MergeQueue::TakenOut {
        id: "e1".to_owned(),
        commit: commit(),
        reason: reason.map(str::to_owned),
    };
    let by_person = MergeQueue::TakenOutByPerson {
        id: "e1".to_owned(),
        commit: commit(),
    };
    let failed = json!("failed_checks");
    let id = "q1".to_owned();
    let queued = MergeQueue::Queued {
        id,
        commit: commit(),
    };
    let entry = json!({ "id": "q1" });
    assert_eq!(said(true, entry, failed.clone()), queued);
    assert_eq!(said(false, Value::Null, failed), MergeQueue::NoQueue);
    for (reason, expected) in [
        (json!("manual"), by_person),
        (json!("merged"), MergeQueue::NotQueued),
        (json!("merge_conflict"), taken_out(Some("merge conflict"))),
        (
            json!("new\n\u{1b}[31mreason"),
            taken_out(Some("new reason")),
        ),
        (Value::Null, taken_out(None)),
    ] {
        assert_eq!(said(true, Value::Null, reason), expected);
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
    let before = read(pull());
    assert_eq!((before.is_draft, before.rules), (false, Rules::Unknown));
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
