//! What Nook does with an answer of GitHub that it cannot read: it refuses it.
//!
//! Each test holds one complete, valid answer of a reader, and the few places where GitHub
//! may leave something out. `assert_malformed_answers_refused` changes every other value of
//! the answer to `null`, to a value of another JSON type, and away, and the reader has to
//! refuse each of them. So a default for something that GitHub did not say, such as a
//! `pageInfo` read as "there are no more pages", fails here.
//!
//! The tests call what the rest of Nook calls, with a `gh` that prints the answer, and
//! name no type that only the reader uses. The nullability is that of
//! <https://docs.github.com/public/fpt/schema.docs.graphql> for GraphQL, and that of the
//! REST documentation for the rest.

use std::path::Path;

use nook_test_support::{
    Allow, FixedGh, TempHome, TestRepo, assert_malformed_answers_refused, write_executable,
};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::closing::{self, Asked, CloseRule, Heard, Unread, Verdict};
use super::{GitHub, MergeMethod, MergeTarget};
use crate::Error;
use crate::environment::Environment;
use crate::issue::{answer, named_issue, open_issues};

/// Runs `work` on a thread that may wait for `gh`, as the daemon does.
fn blocking<R: Send + 'static>(work: impl FnOnce() -> R + Send + 'static) -> R {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    runtime
        .block_on(async { spawn_blocking(work).await })
        .unwrap()
}

/// Whether `read` goes on with each answer, for `assert_malformed_answers_refused`.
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

/// Like `check_github`, for what is asked of the repository that `repo` pushes to.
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

/// What GitHub says about pull request 7, with a value for every field that is asked.
fn pull_request() -> Value {
    let run = json!({
        "__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
        "databaseId": 70, "detailsUrl": "https://github.com/yournook/app/actions/runs/1/job/70",
        "checkSuite": {
            "app": { "slug": "github-actions" },
            "workflowRun": { "event": "push", "workflow": { "name": "CI" } },
        },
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
    let commits = json!({ "nodes": [{ "commit": { "oid": "c1", "statusCheckRollup": rollup } }] });
    json!({
        "state": "OPEN", "isDraft": false, "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
        "reviewDecision": "REVIEW_REQUIRED", "headRefOid": "c1", "baseRefName": "main",
        "baseRef": { "target": { "oid": "b1" } }, "isInMergeQueue": false,
        "autoMergeRequest": { "__typename": "AutoMergeRequest" },
        "latestOpinionatedReviews": page(false, false, &json!([opinion])),
        "reviews": page(false, false, &json!([said("Looks good")])),
        "reviewThreads": page(false, false, &json!([thread])),
        "comments": page(false, false, &json!([said("Thanks")])),
        "commits": commits,
    })
}

#[test]
fn the_status_of_a_pull_request_is_refused_if_it_cannot_be_read() {
    const DELETED: &str = "the account was deleted";
    const ALLOWED: &[Allow] = &[
        Allow::null(
            "data.repository",
            "`repository` is nullable. Nook then has no answer about any pull request and \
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
            "data.repository.p7.autoMergeRequest",
            "`autoMergeRequest` is null while auto-merge is off",
        ),
        Allow::null(
            "data.repository.p7.latestOpinionatedReviews",
            "`latestOpinionatedReviews` is nullable. Nook then sees no review",
        ),
        Allow::null(
            "data.repository.p7.reviews",
            "`reviews` is nullable. Nook then sees no review",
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
            "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].checkSuite.workflowRun",
            "`workflowRun` is null for a check that no workflow made. Nook then takes it to be of \
             any workflow",
        ),
        Allow::null(
            "data.repository.p7.commits.nodes[].commit.statusCheckRollup.contexts.nodes[].targetUrl",
            "`targetUrl` is nullable",
        ),
    ];
    let valid = json!({ "data": { "repository": { "p7": pull_request() } } });
    check_github(&valid, ALLOWED, |github| github.status_of(&[7]).map(drop));
}

#[test]
fn a_workflow_that_the_login_must_not_read_leaves_the_rest_of_the_status() {
    // What `status_of` gets if GitHub refuses the field at the end of `refused`.
    let ask = |refused: [&'static str; 2]| {
        let mut pull = pull_request();
        let rollup = &mut pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
        rollup["contexts"]["nodes"][0]["checkSuite"]["workflowRun"] = Value::Null;
        let mut path = json!([
            "repository",
            "p7",
            "commits",
            "nodes",
            0,
            "commit",
            "statusCheckRollup",
            "contexts",
            "nodes",
            0,
        ]);
        path.as_array_mut()
            .unwrap()
            .extend(refused.map(Value::from));
        let errors = json!([{ "path": path, "message": "Resource not accessible" }]);
        let answer = json!({ "data": { "repository": { "p7": pull } }, "errors": errors });
        blocking(move || {
            let home = TempHome::new();
            // `gh` ends with 1 if the answer has errors. `printf` is a part of the shell.
            let script = format!("#!/bin/sh\nprintf '%s' '{answer}'\nexit 1\n");
            write_executable(&home.path().join("gh"), &script);
            let environment = Environment::from_iter([("PATH", home.path())]);
            let github = GitHub {
                environment: &environment,
                repository: "yournook/app",
            };
            github.status_of(&[7]).map(|mut found| found.remove(&7))
        })
    };

    let status = ask(["checkSuite", "workflowRun"]).unwrap().unwrap();
    assert_eq!(status.checks[0].source, None);
    assert!(ask(["checkSuite", "app"]).is_err());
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
        github.find("nook/1", |_| Ok(true)).map(drop)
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

/// Issue 8 as GitHub gives it in the request for the pull requests.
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

/// Whether `read` goes on with `answer`.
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

/// What the rules about the closed pull request 40 of a task from the issue 52 read, where
/// all of them apply.
fn closed() -> Value {
    let by = json!({ "__typename": "User", "login": "noor" });
    let set = json!({ "label": { "name": "nook: wontfix" }, "actor": by });
    let pull = json!({
        "state": "CLOSED",
        "labels": { "nodes": [{ "name": "nook: wontfix" }] },
        "timelineItems": { "nodes": [set] },
    });
    let issue = json!({
        "number": 52, "state": "CLOSED", "stateReason": "NOT_PLANNED",
        "authorAssociation": "MEMBER", "author": { "login": "mika" },
        "repository": { "nameWithOwner": "yournook/app" },
        "timelineItems": { "nodes": [{ "stateReason": "NOT_PLANNED", "actor": by }] },
    });
    let comment = json!({
        "__typename": "IssueComment", "id": "IC_7",
        "url": "https://github.com/yournook/app/pull/40#issuecomment-7",
        "body": "/nook retry Use a table", "authorAssociation": "MEMBER", "author": by,
        "lastEditedAt": "2026-01-01T00:00:00Z", "editor": { "login": "noor" },
    });
    let items = json!({
        "pageInfo": { "hasPreviousPage": false },
        "nodes": [{ "__typename": "ClosedEvent", "actor": by }, comment],
    });
    let said = json!({
        "authorAssociation": "MEMBER", "author": { "login": "mika" }, "timelineItems": items,
    });
    let closed = json!({
        "nameWithOwner": "yournook/app", "pull40": pull, "task52": issue, "said40": said,
    });
    json!({ "data": { "closed": closed } })
}

const CLOSED: Asked = Asked {
    pull_request: 40,
    issue: Some(52),
};

fn read_closed(github: &GitHub<'_>, asked: &[Asked]) -> Result<Vec<Result<Heard, Error>>, Error> {
    let mut answers = github.ask(&[closing::ask(asked)])?;
    closing::read(&mut answers, asked)
}

/// What is said about one pull request: `None` if it cannot be read, or else each rule that
/// applies, or `None` in its place if what it needs cannot be read.
type Said = Option<Vec<Option<CloseRule>>>;

const LABEL: Option<CloseRule> = Some(CloseRule::Label);
const NOT_PLANNED: Option<CloseRule> = Some(CloseRule::IssueNotPlanned { issue: 52 });
const RETRY: Option<CloseRule> = Some(CloseRule::Retry);

/// What the rules say about each of `asked` if GitHub gives this `answer`, which can have
/// `errors`. That a pull request is not closed anymore is as if no rule applied.
fn verdicts(answer: &Value, asked: &'static [Asked]) -> Vec<Said> {
    let answer = answer.clone();
    blocking(move || {
        let home = TempHome::new();
        // As `gh` ends if there is an error for a part.
        let end = answer.get("errors").map_or("", |_| "exit 1");
        let script = format!("#!/bin/sh\ncat <<'END'\n{answer}\nEND\n{end}\n");
        write_executable(&home.path().join("gh"), &script);
        let path = format!("{}:/usr/bin:/bin", home.path().display());
        let environment = Environment::from_iter([("PATH", path)]);
        let github = GitHub {
            environment: &environment,
            repository: "yournook/app",
        };
        let rule = |verdict: Result<Verdict, Unread>| Some(verdict.ok()?.rule().rule);
        let said = |heard: Result<Heard, Error>| match heard {
            Ok(Heard::Closed(verdicts)) => Some(verdicts.into_iter().map(rule).collect()),
            Ok(Heard::Changed) => Some(Vec::new()),
            Err(_) => None,
        };
        let heard = read_closed(&github, asked).unwrap().into_iter();
        heard.map(said).collect()
    })
}

#[test]
fn what_the_rules_read_about_a_closed_pull_request_is_refused_if_it_cannot_be_read() {
    const ALLOWED: &[Allow] = &[
        Allow::null(
            "data.closed.pull40.timelineItems.nodes[].actor",
            "the account was deleted",
        ),
        Allow::null("data.closed.task52.author", "the account was deleted"),
        Allow::null(
            "data.closed.task52.stateReason",
            "`stateReason` is null for an open issue and for one that was closed long ago",
        ),
        Allow::null(
            "data.closed.task52.timelineItems.nodes[].actor",
            "the account was deleted",
        ),
        Allow::null(
            "data.closed.task52.timelineItems.nodes[].stateReason",
            "a person decides if `stateReason` is null",
        ),
        Allow::null("data.closed.said40.author", "the account was deleted"),
        Allow::null(
            "data.closed.said40.timelineItems.nodes[].actor",
            "a person decides if nobody says who closed it",
        ),
        Allow::null(
            "data.closed.said40.timelineItems.nodes[].author",
            "a person decides if the account was deleted",
        ),
        Allow::null(
            "data.closed.said40.timelineItems.nodes[].lastEditedAt",
            "`lastEditedAt` is null if nobody changed the comment",
        ),
        Allow::null(
            "data.closed.said40.timelineItems.nodes[].editor",
            "a person decides if nobody says who changed it",
        ),
    ];
    check_github(&closed(), ALLOWED, |github| {
        for heard in read_closed(github, &[CLOSED])? {
            if let Heard::Closed(verdicts) = heard? {
                let mut verdicts = verdicts.into_iter();
                verdicts.try_for_each(|it| it.map(drop).map_err(|unread| unread.error))?;
            }
        }
        Ok(())
    });
}

#[test]
fn what_cannot_be_read_for_one_rule_or_pull_request_says_nothing_about_the_others() {
    const BOTH: &[Asked] = &[
        CLOSED,
        Asked {
            pull_request: 41,
            issue: None,
        },
    ];
    let mut whole = closed();
    whole["data"]["closed"]["pull41"] = whole["data"]["closed"]["pull40"].clone();
    whole["data"]["closed"]["said41"] = whole["data"]["closed"]["said40"].clone();
    let other = Some(vec![LABEL, RETRY]);
    let all = [Some(vec![LABEL, NOT_PLANNED, RETRY]), other.clone()];
    assert_eq!(verdicts(&whole, BOTH), all);
    let mut answer = whole.clone();
    answer["data"]["closed"]["said40"]["author"] = json!(1);
    let no_comment = [Some(vec![LABEL, NOT_PLANNED, None]), other.clone()];
    assert_eq!(verdicts(&answer, BOTH), no_comment);
    let mut answer = whole.clone();
    answer["data"]["closed"]["task52"]["state"] = json!(1);
    let no_issue = [Some(vec![LABEL, None, RETRY]), other.clone()];
    assert_eq!(verdicts(&answer, BOTH), no_issue);
    answer["data"]["closed"]["pull40"]["state"] = json!(1);
    assert_eq!(verdicts(&answer, BOTH), [None, other.clone()]);

    // GitHub says that something is missing, however deep. What it sent looks whole.
    let failed = |path: Value| {
        let mut answer = whole.clone();
        answer["errors"] = json!([{ "message": "No access", "path": path }]);
        verdicts(&answer, BOTH)
    };
    for path in [
        json!(["closed", "task52"]),
        json!(["closed", "task52", "stateReason"]),
        json!(["closed", "task52", "timelineItems", "nodes", 0, "actor"]),
        json!([
            "closed",
            "task52",
            "timelineItems",
            "nodes",
            0,
            "stateReason"
        ]),
    ] {
        assert_eq!(failed(path.clone()), no_issue, "{path}");
    }
    for path in [
        json!(["closed", "said40"]),
        json!(["closed", "said40", "timelineItems", "nodes", 1, "editor"]),
    ] {
        assert_eq!(failed(path.clone()), no_comment, "{path}");
    }
    for path in [
        json!(["closed", "pull40"]),
        json!(["closed", "pull40", "labels", "nodes", 0]),
    ] {
        assert_eq!(failed(path.clone()), [None, other.clone()], "{path}");
    }
}

#[test]
fn no_rule_applies_to_a_pull_request_that_the_same_answer_does_not_call_closed() {
    let mut answer = closed();
    let all = Some(vec![LABEL, NOT_PLANNED, RETRY]);
    assert_eq!(verdicts(&answer, &[CLOSED]), [all]);
    for state in ["OPEN", "MERGED"] {
        answer["data"]["closed"]["pull40"]["state"] = json!(state);
        assert_eq!(verdicts(&answer, &[CLOSED]), [Some(vec![])], "{state}");
    }
    answer["data"]["closed"]["pull40"] = Value::Null;
    assert_eq!(verdicts(&answer, &[CLOSED]), [None]);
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
            let status = github.status_of(&[7]);
            status
                .map(|found| found.len())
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

    // A pull request that GitHub does not show is no reason to know nothing of the others.
    let gone = |pull: &mut Value| *pull = Value::Null;
    assert_eq!(status_after(gone, at(json!(["repository", "p7"]))), Ok(0));
}
