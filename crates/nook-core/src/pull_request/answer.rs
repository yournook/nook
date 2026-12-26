//! Asking GitHub for the pull requests of a repository, in one request.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Deserialize;

use super::status::{
    Comment, Conflict, Mergeability, PullRequestCheck, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus, Review, ReviewVerdict, Rules,
};
use crate::Error;
use crate::github::{Answers, Failure, GitHub, Part, is_member, nullable};

/// How many pull requests one request asks for. GitHub limits how much one may ask for.
pub(crate) const BATCH: usize = 20;

/// The longest text of a comment that is kept, in characters. GitHub has the rest.
const LONGEST_COMMENT: usize = 4000;

/// What is asked about each pull request. Only people who can write to the repository
/// can request changes, because anyone can review in a public one. `mergeStateStatus`
/// says whether a rule of the repository stops the merge. Every page says both whether
/// there is one before it and one after it, so that no answer has to be read as a guess.
const FRAGMENTS: &str = "fragment fields on PullRequest {
  state isDraft mergeable mergeStateStatus reviewDecision headRefOid baseRefName
  baseRef { target { oid } }
  latestOpinionatedReviews(first: 30, writersOnly: true) {
    pageInfo { hasNextPage hasPreviousPage } nodes { id state author { login } }
  }
  reviews(last: 30) { pageInfo { hasNextPage hasPreviousPage } nodes { ...said } }
  reviewThreads(last: 50) {
    pageInfo { hasNextPage hasPreviousPage }
    nodes {
      isResolved path line
      comments(first: 10) { pageInfo { hasNextPage hasPreviousPage } nodes { ...said } }
    }
  }
  comments(last: 30) { pageInfo { hasNextPage hasPreviousPage } nodes { ...said } }
  commits(last: 1) { nodes { commit { oid statusCheckRollup {
    state
    contexts(first: 100) {
      pageInfo { hasNextPage hasPreviousPage }
      nodes {
        __typename
        ... on CheckRun {
          name status conclusion databaseId detailsUrl checkSuite { app { slug } }
        }
        ... on StatusContext { context state targetUrl }
      }
    }
  } } } }
}
fragment said on Comment { body authorAssociation author { login } }";

impl GitHub<'_> {
    /// What GitHub says about the pull requests `numbers`, at most [`BATCH`]. One that it
    /// says nothing about is missing.
    pub(crate) fn status_of(
        &self,
        numbers: &[u64],
    ) -> Result<HashMap<u64, PullRequestStatus>, Error> {
        read_statuses(&mut self.ask(&[statuses(numbers)])?, numbers)
    }

    /// The log of the job `job` on GitHub Actions, as the job wrote it.
    pub(crate) fn job_log(&self, job: u64) -> Result<Vec<u8>, Error> {
        self.read(&format!("actions/jobs/{job}/logs"))
    }
}

/// The name of the part with the pull requests.
const PULLS: &str = "repository";

/// Asks for the status of the pull requests `numbers`, at most [`BATCH`].
pub(crate) fn statuses(numbers: &[u64]) -> Part<'static> {
    let mut fields = String::new();
    for number in numbers {
        let _ = write!(
            fields,
            "p{number}: pullRequest(number: {number}) {{ ...fields }} "
        );
    }
    Part {
        name: PULLS,
        fields,
        fragments: FRAGMENTS,
        may_lack: Failure::is_about_a_whole_entry,
    }
}

/// Reads what GitHub said to [`statuses`]. One that it says nothing about is missing.
pub(crate) fn read_statuses(
    answers: &mut Answers,
    numbers: &[u64],
) -> Result<HashMap<u64, PullRequestStatus>, Error> {
    let pulls: Option<HashMap<String, Option<Pull>>> = answers.take(PULLS)?;
    let mut pulls = pulls.unwrap_or_default();
    Ok(numbers
        .iter()
        .filter_map(|&number| {
            let pull = pulls.remove(&format!("p{number}"))??;
            Some((number, pull.into()))
        })
        .collect())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    state: PullState,
    is_draft: bool,
    mergeable: String,
    merge_state_status: String,
    #[serde(deserialize_with = "nullable")]
    review_decision: Option<String>,
    head_ref_oid: String,
    base_ref_name: String,
    #[serde(deserialize_with = "nullable")]
    base_ref: Option<Ref>,
    #[serde(deserialize_with = "nullable")]
    latest_opinionated_reviews: Option<List<Opinion>>,
    #[serde(deserialize_with = "nullable")]
    reviews: Option<List<Said>>,
    review_threads: List<Thread>,
    comments: List<Said>,
    commits: Nodes<CommitNode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum PullState {
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Deserialize)]
struct Ref {
    #[serde(deserialize_with = "nullable")]
    target: Option<Target>,
}

#[derive(Debug, Deserialize)]
struct Target {
    oid: String,
}

#[derive(Debug, Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct List<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    has_previous_page: bool,
}

impl<T> List<T> {
    /// What is in the list. Sets `has_more` if GitHub has more than that.
    fn entries(self, has_more: &mut bool) -> Vec<T> {
        *has_more |= self.page_info.has_next_page || self.page_info.has_previous_page;
        self.nodes
    }
}

/// The author is missing if the account was deleted.
#[derive(Debug, Deserialize)]
struct Author {
    login: String,
}

#[derive(Debug, Deserialize)]
struct Opinion {
    id: String,
    state: String,
    #[serde(deserialize_with = "nullable")]
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
struct Said {
    body: String,
    #[serde(rename = "authorAssociation")]
    association: String,
    #[serde(deserialize_with = "nullable")]
    author: Option<Author>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    is_resolved: bool,
    path: String,
    #[serde(deserialize_with = "nullable")]
    line: Option<u64>,
    comments: List<Said>,
}

#[derive(Debug, Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    oid: String,
    #[serde(deserialize_with = "nullable")]
    status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
struct Rollup {
    state: String,
    contexts: List<Context>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "__typename")]
enum Context {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        name: String,
        status: String,
        #[serde(deserialize_with = "nullable")]
        conclusion: Option<String>,
        #[serde(deserialize_with = "nullable")]
        database_id: Option<u64>,
        #[serde(deserialize_with = "nullable")]
        details_url: Option<String>,
        check_suite: Suite,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: String,
        state: String,
        #[serde(deserialize_with = "nullable")]
        target_url: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
struct Suite {
    #[serde(deserialize_with = "nullable")]
    app: Option<App>,
}

#[derive(Debug, Deserialize)]
struct App {
    slug: String,
}

impl From<Pull> for PullRequestStatus {
    fn from(pull: Pull) -> Self {
        let base_commit = pull.base_ref.and_then(|base| base.target);
        let base_commit = base_commit.map(|target| target.oid);
        let mergeability = match (pull.mergeable.as_str(), &base_commit) {
            ("MERGEABLE", _) => Mergeability::Clean,
            ("CONFLICTING", Some(base_commit)) => Mergeability::Conflict(Conflict {
                base_commit: base_commit.clone(),
                files: None,
            }),
            _ => Mergeability::Unknown,
        };
        let rules = rules(&pull.merge_state_status, pull.review_decision.as_deref());
        let mut has_more = false;
        let reviews = pull
            .latest_opinionated_reviews
            .map_or_default(|list| list.entries(&mut has_more));
        let said = pull
            .reviews
            .map_or_default(|list| list.entries(&mut has_more));
        let mut comments: Vec<Comment> = said
            .into_iter()
            .filter_map(|said| said.comment(None, None))
            .collect();
        let threads = pull.review_threads.entries(&mut has_more).into_iter();
        for thread in threads.filter(|thread| !thread.is_resolved) {
            for said in thread.comments.entries(&mut has_more) {
                comments.extend(said.comment(Some(&thread.path), thread.line));
            }
        }
        for said in pull.comments.entries(&mut has_more) {
            comments.extend(said.comment(None, None));
        }

        let commit = pull.commits.nodes.into_iter().next();
        // The list can be behind the branch for a moment.
        let rollup = commit
            .filter(|node| node.commit.oid == pull.head_ref_oid)
            .and_then(|node| node.commit.status_check_rollup);
        let checks = rollup.map_or_default(|rollup| rollup.checks(&mut has_more));
        Self {
            state: match pull.state {
                PullState::Open => PullRequestState::Open,
                PullState::Closed => PullRequestState::Closed,
                PullState::Merged => PullRequestState::Merged,
            },
            commit: pull.head_ref_oid,
            base: pull.base_ref_name,
            base_commit,
            mergeability,
            reviews: reviews.into_iter().filter_map(Opinion::review).collect(),
            comments,
            has_more,
            is_draft: pull.is_draft,
            rules,
            checks_registered: !checks.is_empty(),
            checks,
        }
    }
}

/// What the rules of the repository say, from GitHub's `mergeStateStatus` and
/// `reviewDecision`. GitHub says `BEHIND` only if the branch has to be up to date. A draft
/// hides every rule but the one about reviews, and a conflict or a failed check needs the
/// user anyway.
fn rules(merge_state: &str, review: Option<&str>) -> Rules {
    let needs_approval = matches!(review, Some("REVIEW_REQUIRED" | "CHANGES_REQUESTED"));
    match merge_state {
        "UNKNOWN" => Rules::Unknown,
        "BLOCKED" | "DRAFT" if needs_approval => Rules::NeedsApproval,
        "BLOCKED" => Rules::Blocked,
        "BEHIND" => Rules::Behind,
        _ => Rules::Met,
    }
}

impl Rollup {
    fn checks(self, has_more: &mut bool) -> Vec<PullRequestCheck> {
        let mut is_cut = false;
        let listed = self.contexts.entries(&mut is_cut);
        *has_more |= is_cut;
        // Another check may have failed next to one that was cancelled.
        let others = listed.iter().map(|it| !it.was_cancelled());
        let others: Vec<bool> = others.collect();
        let mut checks: Vec<PullRequestCheck> = listed.into_iter().map(Context::check).collect();
        let has = |outcome| {
            let mut counted = checks.iter().zip(&others);
            counted.any(|(check, counts)| *counts && check.outcome == outcome)
        };
        // One that is not in the list must not go unnoticed.
        let hidden = match self.state.as_str() {
            "FAILURE" | "ERROR" if !has(PullRequestCheckOutcome::Failed) => {
                Some(PullRequestCheckOutcome::Failed)
            }
            "PENDING" | "EXPECTED" if !has(PullRequestCheckOutcome::Running) => {
                Some(PullRequestCheckOutcome::Running)
            }
            _ => None,
        };
        if is_cut && let Some(outcome) = hidden {
            checks.push(PullRequestCheck {
                name: "a check that only GitHub lists".to_owned(),
                outcome,
                url: None,
                job: None,
                log: None,
                job_end: None,
            });
        }
        checks
    }
}

impl Context {
    fn was_cancelled(&self) -> bool {
        matches!(self, Self::CheckRun { conclusion, .. }
            if matches!(conclusion.as_deref(), Some("CANCELLED" | "STALE")))
    }

    fn check(self) -> PullRequestCheck {
        use PullRequestCheckOutcome::{CutOff, Failed, Passed, Running};

        match self {
            Self::CheckRun {
                name,
                status,
                conclusion,
                database_id,
                details_url,
                check_suite,
            } => {
                let app = check_suite.app;
                let is_action = app.is_some_and(|app| app.slug == "github-actions");
                PullRequestCheck {
                    name: clean(&name),
                    outcome: match conclusion.as_deref() {
                        _ if status != "COMPLETED" => Running,
                        Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => Passed,
                        // The job of GitHub Actions says more, and counts as failed until then.
                        Some("CANCELLED" | "STALE") if !is_action => CutOff,
                        _ => Failed,
                    },
                    url: details_url,
                    job: database_id.filter(|_| is_action),
                    log: None,
                    job_end: None,
                }
            }
            Self::StatusContext {
                context,
                state,
                target_url,
            } => PullRequestCheck {
                name: clean(&context),
                outcome: match state.as_str() {
                    "SUCCESS" => Passed,
                    "PENDING" | "EXPECTED" => Running,
                    _ => Failed,
                },
                url: target_url,
                job: None,
                log: None,
                job_end: None,
            },
        }
    }
}

impl Opinion {
    fn review(self) -> Option<Review> {
        let verdict = match self.state.as_str() {
            "APPROVED" => ReviewVerdict::Approved,
            "CHANGES_REQUESTED" => ReviewVerdict::ChangesRequested,
            _ => return None,
        };
        Some(Review {
            id: self.id,
            author: login(self.author),
            verdict,
            is_answered: false,
        })
    }
}

impl Said {
    /// This as a comment, unless it has no text, as most approvals.
    fn comment(self, path: Option<&str>, line: Option<u64>) -> Option<Comment> {
        let body = kept_of_comment(&self.body);
        if body.is_empty() {
            return None;
        }
        Some(Comment {
            author: login(self.author),
            path: path.map(clean),
            line,
            body,
            by_member: is_member(&self.association),
        })
    }
}

fn login(author: Option<Author>) -> String {
    author.map_or_else(|| "ghost".to_owned(), |author| author.login)
}

/// What is kept of a comment with this `text`: at most [`LONGEST_COMMENT`] characters, and
/// `…` if there were more.
pub(crate) fn kept_of_comment(text: &str) -> String {
    let text = clean(text.trim());
    let mut kept: String = text.chars().take(LONGEST_COMMENT).collect();
    if kept.len() < text.len() {
        kept.push('…');
    }
    kept
}

/// `text` without the control characters that could change a terminal.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|&char| !char.is_control() || matches!(char, '\n' | '\t'))
        .collect()
}

#[cfg(test)]
mod tests {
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
    fn every_kind_of_check_is_read() {
        use PullRequestCheckOutcome::{CutOff, Failed, Passed, Running};

        let run = |name: &str, status: &str, conclusion: Option<&str>, app: &str| {
            json!({
                "__typename": "CheckRun", "name": name, "status": status,
                "conclusion": conclusion, "databaseId": 7, "detailsUrl": null,
                "checkSuite": { "app": { "slug": app } },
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
                "checkSuite": { "app": app },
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
}
