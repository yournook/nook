//! Asking GitHub for the pull requests of a repository, in one request.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::Deserialize;

use super::alike::tell_apart;
use super::status::{
    Comment, Conflict, Mergeability, PullRequestCheck, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus, Review, ReviewVerdict, Rules,
};
use super::succession::CheckSource;
use crate::Error;
use crate::github::{Answers, GitHub, Part, address, exact, is_member, name, nullable};
use crate::text::plain;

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
  baseRef { target { oid } } isInMergeQueue autoMergeRequest { __typename }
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
          name status conclusion databaseId detailsUrl
          checkSuite { app { slug } workflowRun { event workflow { name } } }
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
        // A login that must not read workflows gets all of the rest.
        may_lack: |failure| failure.is_about_a_whole_entry() || failure.is_about("workflowRun"),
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
    /// As it is, because Git finds the branch by it.
    base_ref_name: String,
    #[serde(deserialize_with = "nullable")]
    base_ref: Option<Ref>,
    is_in_merge_queue: bool,
    /// It is there while auto-merge is on.
    #[serde(deserialize_with = "nullable")]
    auto_merge_request: Option<AutoMerge>,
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
#[serde(tag = "__typename")]
enum AutoMerge {
    AutoMergeRequest,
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
    #[serde(deserialize_with = "name")]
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
    #[serde(deserialize_with = "exact")]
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
        #[serde(deserialize_with = "name")]
        name: String,
        status: String,
        #[serde(deserialize_with = "nullable")]
        conclusion: Option<String>,
        #[serde(deserialize_with = "nullable")]
        database_id: Option<u64>,
        #[serde(deserialize_with = "address")]
        details_url: Option<String>,
        check_suite: Suite,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        #[serde(deserialize_with = "name")]
        context: String,
        state: String,
        #[serde(deserialize_with = "address")]
        target_url: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    #[serde(deserialize_with = "nullable")]
    app: Option<App>,
    #[serde(deserialize_with = "nullable")]
    workflow_run: Option<WorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    event: String,
    workflow: Workflow,
}

#[derive(Debug, Deserialize)]
struct Workflow {
    #[serde(deserialize_with = "name")]
    name: String,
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
            base: pull.base_ref_name.into(),
            base_commit,
            mergeability,
            reviews: reviews.into_iter().filter_map(Opinion::review).collect(),
            comments,
            has_more,
            is_draft: pull.is_draft,
            auto_merge: Some(pull.is_in_merge_queue || pull.auto_merge_request.is_some()),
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
                alike: None,
                source: None,
                outcome,
                kept: false,
                url: None,
                job: None,
                log: None,
                job_end: None,
            });
        }
        tell_apart(&mut checks);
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
                let app = check_suite.app.map(|app| app.slug);
                let is_action = app.as_deref() == Some("github-actions");
                let run = check_suite.workflow_run;
                // Without the workflow of a job, it is not known what else is one of it.
                let source = (!is_action || run.is_some()).then(|| {
                    let (workflow, event) = run.map(|run| (run.workflow.name, run.event)).unzip();
                    CheckSource::CheckRun {
                        app,
                        workflow,
                        event,
                    }
                });
                PullRequestCheck {
                    name,
                    alike: None,
                    source,
                    outcome: match conclusion.as_deref() {
                        _ if status != "COMPLETED" => Running,
                        Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => Passed,
                        // The job of GitHub Actions says more, and counts as failed until then.
                        Some("CANCELLED" | "STALE") if !is_action => CutOff,
                        _ => Failed,
                    },
                    kept: false,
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
                name: context,
                alike: None,
                source: Some(CheckSource::CommitStatus),
                outcome: match state.as_str() {
                    "SUCCESS" => Passed,
                    "PENDING" | "EXPECTED" => Running,
                    _ => Failed,
                },
                kept: false,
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
            path: path.map(str::to_owned),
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
    // Every kind of line break becomes one that a quote of the comment marks.
    let text = plain(text.trim());
    let mut kept: String = text.chars().take(LONGEST_COMMENT).collect();
    if kept.len() < text.len() {
        kept.push('…');
    }
    kept
}

#[cfg(test)]
mod tests;
