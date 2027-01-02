//! Nook refuses an answer of GitHub that it cannot read. A default for something that GitHub did
//! not say, such as a `pageInfo` read as "there are no more pages", fails here.
//!
//! The tests name no type that only the reader uses. The nullability is that of
//! <https://docs.github.com/public/fpt/schema.docs.graphql> for GraphQL, and that of the REST
//! documentation for the rest.

use std::path::Path;

use nook_test_support::{
    Allow, FixedGh, TempHome, TestRepo, assert_malformed_answers_refused, write_executable,
};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::{Asked, GitHub, MergeMethod, MergeTarget};
use crate::Error;
use crate::records::issue::{answer, named_issue, open_issues};
use crate::system::environment::Environment;

const SEVEN: Asked = Asked {
    number: 7,
    for_a_merge: true,
};

fn blocking<R: Send + 'static>(work: impl FnOnce() -> R + Send + 'static) -> R {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    runtime
        .block_on(async { spawn_blocking(work).await })
        .unwrap()
}

fn check_github(
    valid: &Value,
    allowed: &'static [Allow],
    read: impl Fn(&GitHub<'_>) -> Result<(), Error> + Send + 'static,
) {
    let valid = valid.clone();
    blocking(move || {
        let home = TempHome::new();
        let gh = FixedGh::new(home.path());
        let environment = Environment::from_iter([("PATH", gh.path())]);
        let github = GitHub {
            environment: &environment,
            repository: "yournook/app",
        };
        assert_malformed_answers_refused(&valid, allowed, |bytes| {
            gh.print(bytes);
            read(&github).is_ok()
        });
    });
}

fn check_issues(
    valid: &Value,
    allowed: &'static [Allow],
    read: impl Fn(&Path, &Environment) -> Result<(), Error> + Send + 'static,
) {
    let valid = valid.clone();
    blocking(move || {
        let home = TempHome::new();
        let gh = FixedGh::new(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["remote", "add", "origin", "git@github.com:yournook/app.git"]);
        let environment = Environment::from_iter([("PATH", gh.path())]);
        assert_malformed_answers_refused(&valid, allowed, |bytes| {
            gh.print(bytes);
            read(repo.path(), &environment).is_ok()
        });
    });
}

fn page(has_next: bool, has_previous: bool, nodes: &Value) -> Value {
    let info = json!({ "hasNextPage": has_next, "hasPreviousPage": has_previous });
    json!({ "pageInfo": info, "nodes": nodes })
}

fn said(body: &str) -> Value {
    json!({ "body": body, "authorAssociation": "MEMBER", "author": { "login": "mika" } })
}

fn pull_request() -> Value {
    let run = json!({
        "__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
        "databaseId": 70, "detailsUrl": "https://github.com/yournook/app/actions/runs/1/job/70",
        "checkSuite": { "status": "COMPLETED", "app": { "slug": "github-actions" } },
    });
    let context = json!({
        "__typename": "StatusContext", "context": "ci/lint", "state": "SUCCESS",
        "targetUrl": "https://ci.example.com/lint",
    });
    let opinion = json!({ "id": "r1", "state": "APPROVED", "author": { "login": "mika" } });
    let thread = json!({
        "isResolved": false, "path": "src/lib.rs", "line": 3,
        "comments": page(false, false, &json!([said("Why?")])),
    });
    let rollup = json!({
        "state": "FAILURE", "contexts": page(false, false, &json!([run, context])),
    });
    let suite = json!({
        "status": "COMPLETED", "conclusion": "FAILURE", "app": { "slug": "github-actions" },
        "workflowRun": {
            "event": "push", "runNumber": 1, "workflow": { "databaseId": 2, "name": "Tests" },
        },
    });
    let suites = page(false, false, &json!([suite]));
    let suites = json!({ "nodes": [{ "commit": { "oid": "c1", "checkSuites": suites } }] });
    let commits = json!({ "nodes": [{ "commit": { "oid": "c1", "statusCheckRollup": rollup } }] });
    json!({
        "state": "OPEN", "isDraft": false, "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
        "reviewDecision": "REVIEW_REQUIRED", "headRefOid": "c1", "baseRefName": "main",
        "baseRef": { "target": { "oid": "b1" } },
        "isMergeQueueEnabled": true, "mergeQueueEntry": { "id": "q1" },
        "timelineItems": { "nodes": [{ "id": "e1", "reason": "failed_checks" }] },
        "latestOpinionatedReviews": page(false, false, &json!([opinion])),
        "reviews": page(false, false, &json!([said("Looks good")])),
        "reviewThreads": page(false, false, &json!([thread])),
        "comments": page(false, false, &json!([said("Thanks")])),
        "commits": commits,
        "suites": suites,
        "project": { "defaultBranchRef": { "name": "main", "target": { "oid": "b1" } } },
    })
}

const DELETED: &str = "the account was deleted";
const OF_A_STATUS: &[Allow] = &[
    Allow::null(
        "data.repository",
        "`repository` is nullable. nook then has no answer about any pull request and \
         records each as unreachable, as it does if `gh` fails",
    ),
    Allow::null_or_missing(
        "data.repository.p7",
        "a pull request that GitHub does not show is recorded as unreachable",
    ),
    Allow::null(
        "data.repository.p7.reviewDecision",
        "`reviewDecision` is null if no rule of the repository asks for a review",
    ),
    Allow::null(
        "data.repository.p7.baseRef",
        "`baseRef` is nullable: the base branch can be deleted",
    ),
    Allow::null(
        "data.repository.p7.baseRef.target",
        "`Ref.target` is nullable",
    ),
    Allow::null(
        "data.repository.p7.mergeQueueEntry",
        "`mergeQueueEntry` is null while it is not in the merge queue",
    ),
    Allow::null(
        "data.repository.p7.timelineItems.nodes[].reason",
        "`RemovedFromMergeQueueEvent.reason` is nullable",
    ),
    Allow::null(
        "data.repository.p7.latestOpinionatedReviews",
        "`latestOpinionatedReviews` is nullable. nook then sees no review",
    ),
    Allow::null(
        "data.repository.p7.reviews",
        "`reviews` is nullable. nook then sees no review",
    ),
    Allow::null(
        "data.repository.p7.latestOpinionatedReviews.nodes[].author",
        DELETED,
    ),
    Allow::null("data.repository.p7.reviews.nodes[].author", DELETED),
    Allow::null("data.repository.p7.comments.nodes[].author", DELETED),
    Allow::null(
        "data.repository.p7.reviewThreads.nodes[].comments.nodes[].author",
        DELETED,
    ),
    Allow::null(
        "data.repository.p7.reviewThreads.nodes[].line",
        "`line` is null for a comment on a file, or on a line that is gone",
    ),
    Allow::null(
        "data.repository.p7.commits.nodes[].commit.statusCheckRollup",
        "`statusCheckRollup` is null while no check is registered",
    ),
    Allow::null(
        "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].conclusion",
        "`conclusion` is null while the check has not completed",
    ),
    Allow::null(
        "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].databaseId",
        "`databaseId` is nullable",
    ),
    Allow::null(
        "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].detailsUrl",
        "`detailsUrl` is nullable",
    ),
    Allow::null(
        "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].checkSuite.app",
        "`app` is null for a check that no app made",
    ),
    Allow::null(
        "data.repository.p7.suites.nodes[].commit.checkSuites",
        "`checkSuites` is nullable. One of them may run then, as far as nook knows",
    ),
    Allow::null(
        "data.repository.p7.suites.nodes[].commit.checkSuites.nodes[].app",
        "`app` is null for a check that no app made",
    ),
    Allow::null(
        "data.repository.p7.suites.nodes[].commit.checkSuites.nodes[].conclusion",
        "`conclusion` is null while the run has not ended",
    ),
    Allow::null(
        "data.repository.p7.suites.nodes[].commit.checkSuites.nodes[].workflowRun",
        "`workflowRun` is null for the checks of other apps",
    ),
    Allow::null(
        "data.repository.p7.suites.nodes[].commit.checkSuites.nodes[].workflowRun.workflow.databaseId",
        "`databaseId` is nullable. The run then counts for itself",
    ),
    Allow::null(
        "data.repository.p7.project.defaultBranchRef",
        "`defaultBranchRef` is null for a repository without branches",
    ),
    Allow::null(
        "data.repository.p7.project.defaultBranchRef.target",
        "`Ref.target` is nullable",
    ),
    Allow::null(
        "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].targetUrl",
        "`targetUrl` is nullable",
    ),
];

#[test]
fn the_status_of_a_pull_request_is_refused_if_it_cannot_be_read() {
    let valid = json!({ "data": { "repository": { "p7": pull_request() } } });
    check_github(&valid, OF_A_STATUS, |github| {
        github.status_of(SEVEN).map(drop)
    });
}

#[test]
fn the_ways_to_merge_are_refused_if_they_cannot_be_read() {
    let repository = json!({
        "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": false,
        "viewerDefaultMergeMethod": "SQUASH",
    });
    let valid = json!({ "data": { "repository": repository } });
    check_github(&valid, &[], |github| github.merge_methods().map(drop));
}

#[test]
fn a_merge_that_github_does_not_confirm_is_refused() {
    const ALLOWED: &[Allow] = &[
        Allow::unread(
            "sha",
            "the commit of the merge is not used, the status is asked again",
        ),
        Allow::unread("message", "the text is not used"),
    ];
    let valid =
        json!({ "sha": "c0de", "merged": true, "message": "Pull Request successfully merged" });
    let target = MergeTarget {
        repository: "yournook/app".to_owned(),
        number: 7,
        base: "main".to_owned(),
        commit: "c1".to_owned(),
        into_queue: false,
    };
    check_github(&valid, ALLOWED, move |github| {
        github.merge(&target, MergeMethod::Squash)
    });
}

#[test]
fn a_close_that_github_does_not_confirm_is_refused() {
    const ALLOWED: &[Allow] = &[
        Allow::unread("number", "the number is that of the request"),
        Allow::unread("html_url", "the page is already known"),
        Allow::unread("title", "the title is already known"),
    ];
    let valid = json!({
        "number": 7, "html_url": "https://github.com/yournook/app/pull/7", "title": "Fix it",
        "state": "closed",
    });
    check_github(&valid, ALLOWED, |github| github.close(7));
}

#[test]
fn what_github_says_to_a_comment_is_not_read() {
    const ALLOWED: &[Allow] = &[
        Allow::unread("", "a comment that GitHub took is there, whatever it says"),
        Allow::unread("id", "the comment is not used again"),
    ];
    check_github(&json!({ "id": 1 }), ALLOWED, |github| {
        github.comment(7, "Not needed").map(drop)
    });
}

fn opened() -> Value {
    json!({ "number": 7, "html_url": "https://github.com/yournook/app/pull/7", "title": "Fix it" })
}

#[test]
fn the_pull_requests_of_a_branch_are_refused_if_one_cannot_be_read() {
    const ALLOWED: &[Allow] = &[Allow::null(
        "[].merged_at",
        "`merged_at` is null if it was not merged",
    )];
    let mut listed = opened();
    listed["state"] = json!("closed");
    listed["merged_at"] = json!("2026-12-28T10:00:00Z");
    listed["head"] = json!({ "sha": "c0ffee" });
    listed["base"] = json!({ "ref": "main" });
    check_github(&json!([listed]), ALLOWED, |github| {
        github.find("nook/1", "c0de", |_| Ok(true)).map(drop)
    });
}

#[test]
fn an_opened_pull_request_is_refused_if_it_cannot_be_read() {
    check_github(&opened(), &[], |github| github.open(&json!({})).map(drop));
}

fn issue(number: u64) -> Value {
    json!({
        "number": number, "html_url": format!("https://github.com/yournook/app/issues/{number}"),
        "title": "Fix it", "body": "Now.", "labels": [{ "name": "bug" }], "state": "open",
    })
}

#[test]
fn the_issues_are_refused_if_the_list_cannot_be_read() {
    const ALLOWED: &[Allow] = &[
        Allow::null("[].body", "`body` is null if nobody wrote a text"),
        Allow::missing(
            "[].pull_request",
            "only a pull request has it, and GitHub lists those too",
        ),
    ];
    let mut pull_request = issue(9);
    pull_request["pull_request"] = json!({});
    let valid = json!([issue(8), pull_request]);
    check_issues(&valid, ALLOWED, |repo, environment| {
        open_issues(repo, environment).map(drop)
    });
}

#[test]
fn an_issue_is_refused_if_it_cannot_be_read() {
    const ALLOWED: &[Allow] = &[Allow::null("body", "`body` is null if nobody wrote a text")];
    check_issues(&issue(8), ALLOWED, |repo, environment| {
        named_issue(repo, environment, 8).map(drop)
    });
}

fn labeled_issue() -> Value {
    let whole = |node: Value| json!({ "pageInfo": { "hasNextPage": false }, "nodes": [node] });
    let blocker = json!({ "number": 4, "repository": { "nameWithOwner": "yournook/app" } });
    json!({
        "number": 8, "url": "https://github.com/yournook/app/issues/8", "title": "Fix it",
        "state": "CLOSED", "stateReason": "COMPLETED", "authorAssociation": "MEMBER",
        "updatedAt": "2026-01-01T00:00:00Z", "author": { "login": "mika" }, "repository": { "nameWithOwner": "yournook/app" },
        "labels": whole(json!({ "name": "nook" })), "blockedBy": whole(blocker),
    })
}

#[test]
fn the_labeled_issues_are_refused_if_the_list_cannot_be_read() {
    const ALLOWED: &[Allow] = &[
        Allow::null(
            "data.issues.issues.pageInfo.endCursor",
            "`endCursor` is null if the list is empty",
        ),
        Allow::null(
            "data.issues.issues.nodes[].author",
            "the account was deleted",
        ),
        Allow::null(
            "data.issues.issues.nodes[].stateReason",
            "`stateReason` is null for an open issue and for one that was closed long ago",
        ),
    ];
    let info = json!({ "hasNextPage": false, "endCursor": "c1" });
    let list = json!({ "pageInfo": info, "nodes": [labeled_issue()] });
    let read = |github: &GitHub<'_>| {
        let mut answers = github.ask(&[answer::list("nook", None)])?;
        answer::read_list(&mut answers, github.repository).map(drop)
    };
    let mut valid = json!({ "data": { "issues": { "issues": list } } });
    check_github(&valid, ALLOWED, read);

    // A list that GitHub cut must not look whole.
    for cut in [
        "/data/issues/issues",
        "/data/issues/issues/nodes/0/labels",
        "/data/issues/issues/nodes/0/blockedBy",
    ] {
        let mut answer = valid.clone();
        let list = answer.pointer_mut(cut).unwrap();
        list["pageInfo"] = json!({ "hasNextPage": true, "endCursor": null });
        assert!(!is_read(&answer, read), "{cut}");
    }
    valid["data"]["issues"]["issues"]["pageInfo"]["hasNextPage"] = json!(true);
    assert!(is_read(&valid, read));
}

fn is_read(
    answer: &Value,
    read: impl Fn(&GitHub<'_>) -> Result<(), Error> + Send + 'static,
) -> bool {
    let answer = answer.to_string();
    blocking(move || {
        let home = TempHome::new();
        let gh = FixedGh::new(home.path());
        gh.print(answer.as_bytes());
        let environment = Environment::from_iter([("PATH", gh.path())]);
        read(&GitHub {
            environment: &environment,
            repository: "yournook/app",
        })
        .is_ok()
    })
}

#[test]
fn a_labeled_issue_is_refused_if_it_cannot_be_read() {
    const ALLOWED: &[Allow] = &[
        Allow::null(
            "data.named.i8",
            "`issue` is null if the repository does not have it any more",
        ),
        Allow::null("data.named.i8.author", "the account was deleted"),
        Allow::null(
            "data.named.i8.stateReason",
            "`stateReason` is null for an open issue and for one that was closed long ago",
        ),
    ];
    let mut issue = labeled_issue();
    issue["body"] = json!("Now.");
    let named = json!({ "nameWithOwner": "yournook/app", "i8": issue });
    let valid = json!({ "data": { "named": named } });
    check_github(&valid, ALLOWED, |github| {
        let mut answers = github.ask(&[answer::named(&[8])])?;
        answer::read_named(&mut answers, github.repository, &[8]).map(drop)
    });
}

#[test]
fn the_commit_of_a_branch_is_refused_if_it_cannot_be_read() {
    const ALLOWED: &[Allow] = &[Allow::null(
        "data.head.ref",
        "`ref` is null if there is no such branch",
    )];
    let valid = json!({ "data": { "head": { "ref": { "target": { "oid": "c0ffee" } } } } });
    check_github(&valid, ALLOWED, |github| {
        let mut answers = github.ask(&[answer::head("main")])?;
        answer::read_head(&mut answers, github.repository).map(drop)
    });
}

/// `gh` prints what GitHub could read and ends with 1 if there is an error for a part.
#[test]
fn a_status_is_refused_if_github_could_not_read_a_part_of_it() {
    let status_after = |changed: fn(&mut Value), errors: Value| {
        let mut pull = pull_request();
        changed(&mut pull);
        let answer = json!({ "data": { "repository": { "p7": pull } }, "errors": errors });
        blocking(move || {
            let home = TempHome::new();
            let script = format!(
                "#!/bin/sh\ncat <<'END'\n{answer}\nEND\necho 'gh: No access' >&2\nexit 1\n"
            );
            write_executable(&home.path().join("gh"), &script);
            let path = format!("{}:/usr/bin:/bin", home.path().display());
            let environment = Environment::from_iter([("PATH", path)]);
            let github = GitHub {
                environment: &environment,
                repository: "yournook/app",
            };
            let status = github.status_of(SEVEN);
            status
                .map(|found| found.is_some())
                .map_err(|error| error.to_string())
        })
    };
    let at = |path: Value| json!([{ "message": "No access", "path": path }]);
    let refused = Err("GitHub did not answer as expected: No access".to_owned());

    let no_reviews = |pull: &mut Value| pull["latestOpinionatedReviews"] = Value::Null;
    let path = json!(["repository", "p7", "latestOpinionatedReviews"]);
    assert_eq!(status_after(no_reviews, at(path)), refused);
    let no_checks =
        |pull: &mut Value| pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = Value::Null;
    let path = json!([
        "repository",
        "p7",
        "commits",
        "nodes",
        0,
        "commit",
        "statusCheckRollup"
    ]);
    assert_eq!(status_after(no_checks, at(path)), refused);
    let nowhere = json!([{ "message": "No access" }]);
    assert_eq!(status_after(|_| {}, nowhere), refused);

    let gone = |pull: &mut Value| *pull = Value::Null;
    assert_eq!(
        status_after(gone, at(json!(["repository", "p7"]))),
        Ok(false)
    );
}
