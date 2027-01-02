use std::collections::HashMap;
use std::fmt::Write as _;

use nook_protocol::text::{plain, short_line};
use serde::Deserialize;

use super::MergeQueue;
use super::status::{
    Comment, Conflict, DefaultBranch, IfNookMerges, Mergeability, NotPassed, PullRequestCheck,
    PullRequestCheckOutcome, PullRequestState, PullRequestStatus, Review, ReviewVerdict, Rules,
};
use crate::Error;
use crate::repository::github::{
    Answers, Failure, GitHub, Part, address, exact, is_member, name, nullable, unreadable,
};

mod runs;

/// GitHub limits how much one request may ask for.
pub(crate) const BATCH: usize = 20;

/// The most characters that are kept. GitHub has the rest.
const LONGEST_COMMENT: usize = 4000;

/// Only people who can write to the repository can request changes, because anyone can review in a
/// public one. `mergeStateStatus` says whether a rule of the repository stops the merge. Every page
/// says both whether there is one before it and one after it, so that no answer has to be read as a
/// guess.
const FRAGMENTS: &str = "fragment fields on PullRequest {
  state isDraft mergeable mergeStateStatus reviewDecision headRefOid baseRefName
  baseRef { target { oid } }
  isMergeQueueEnabled mergeQueueEntry { id }
  timelineItems(last: 1, itemTypes: [REMOVED_FROM_MERGE_QUEUE_EVENT]) {
    nodes { ... on RemovedFromMergeQueueEvent { id reason } }
  }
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
          checkSuite { status app { slug } }
        }
        ... on StatusContext { context state targetUrl }
      }
    }
  } } } }
}
fragment said on Comment { body authorAssociation author { login } }";

/// A run that waits, for example for another one of its group, has no job yet, and then the list of
/// the checks does not have it. Every app that could check something has a suite, also if it never
/// does, so only those of GitHub Actions say something.
///
/// The settings of a project are in the default branch, which need not be the base.
const IF_NOOK_MERGES: &str = "suites: commits(last: 1) { nodes { commit { oid \
                              checkSuites(first: 100) { \
                              pageInfo { hasNextPage hasPreviousPage } \
                              nodes { status conclusion app { slug } \
                              workflowRun { event runNumber workflow { databaseId name } } \
                              } } } } } \
                              project: baseRepository { \
                              defaultBranchRef { name target { oid } } }";

/// A pull request that GitHub is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) number: u64,
    /// Nook may merge it by itself, so it has to know more.
    pub(crate) for_a_merge: bool,
}

impl GitHub<'_> {
    pub(crate) fn status_of(&self, asked: Asked) -> Result<Option<PullRequestStatus>, Error> {
        let asked = [asked];
        let mut answers = self.ask(&[statuses(PULLS, &asked)])?;
        Ok(read_statuses(&mut answers, PULLS, &asked)?.remove(&asked[0].number))
    }

    pub(crate) fn job_log(&self, job: u64) -> Result<Vec<u8>, Error> {
        self.read(&format!("actions/jobs/{job}/logs"))
    }
}

pub(crate) const PULLS: &str = "repository";

/// The closed pull requests have a part of their own, so that what is wrong with one of them is no
/// reason to know nothing of an open one.
pub(crate) const CLOSED_PULLS: &str = "closed";

pub(crate) fn statuses(name: &'static str, asked: &[Asked]) -> Part<'static> {
    let mut fields = String::new();
    for Asked {
        number,
        for_a_merge,
    } in asked
    {
        let more = if *for_a_merge { IF_NOOK_MERGES } else { "" };
        let _ = write!(
            fields,
            "p{number}: pullRequest(number: {number}) {{ ...fields {more}}} "
        );
    }
    Part {
        name,
        fields,
        fragments: FRAGMENTS,
        may_lack: Failure::is_about_a_whole_entry,
    }
}

pub(crate) fn read_statuses(
    answers: &mut Answers,
    name: &str,
    asked: &[Asked],
) -> Result<HashMap<u64, PullRequestStatus>, Error> {
    let pulls: Option<HashMap<String, Option<Pull>>> = answers.take(name)?;
    let mut pulls = pulls.unwrap_or_default();
    let mut statuses = HashMap::new();
    for Asked {
        number,
        for_a_merge,
    } in asked
    {
        let Some(mut pull) = pulls.remove(&format!("p{number}")).flatten() else {
            continue;
        };
        let known = for_a_merge.then(|| pull.if_nook_merges()).transpose()?;
        let mut status = PullRequestStatus::from(pull);
        if let Some((has_open_run, known)) = known {
            status.has_open_suite |= has_open_run;
            status.if_nook_merges = Some(Box::new(known));
        }
        statuses.insert(*number, status);
    }
    Ok(statuses)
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
    /// Git finds the branch by this name.
    base_ref_name: String,
    #[serde(deserialize_with = "nullable")]
    base_ref: Option<Ref>,
    is_merge_queue_enabled: bool,
    #[serde(deserialize_with = "nullable")]
    merge_queue_entry: Option<Entry>,
    timeline_items: Nodes<Removed>,
    #[serde(deserialize_with = "nullable")]
    latest_opinionated_reviews: Option<List<Opinion>>,
    #[serde(deserialize_with = "nullable")]
    reviews: Option<List<Said>>,
    review_threads: List<Thread>,
    comments: List<Said>,
    commits: Nodes<CommitNode>,
    /// This and the next one are only there if they were asked for.
    suites: Option<Nodes<runs::SuitesNode>>,
    project: Option<Project>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    #[serde(deserialize_with = "nullable")]
    default_branch_ref: Option<NamedRef>,
}

#[derive(Debug, Deserialize)]
struct NamedRef {
    name: String,
    #[serde(deserialize_with = "nullable")]
    target: Option<Target>,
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
struct Entry {
    id: String,
}

#[derive(Debug, Deserialize)]
struct Removed {
    id: String,
    #[serde(deserialize_with = "nullable")]
    reason: Option<String>,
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
    /// Sets `has_more` if GitHub has more.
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
    status: String,
    #[serde(deserialize_with = "nullable")]
    app: Option<App>,
}

#[derive(Debug, Deserialize)]
struct App {
    slug: String,
}

impl Pull {
    /// Returns first whether a run has not ended.
    fn if_nook_merges(&mut self) -> Result<(bool, IfNookMerges), Error> {
        let suites = { self.suites.take() }.ok_or_else(|| unreadable("it has no check suites"))?;
        let project = { self.project.take() }.ok_or_else(|| unreadable("it has no repository"))?;
        let runs = runs::ended(suites, &self.head_ref_oid);
        let (is_open, of_all) = self.all_checks();
        let default_branch = project.default_branch_ref.and_then(|branch| {
            Some(DefaultBranch {
                name: branch.name,
                commit: branch.target?.oid,
            })
        });
        let known = IfNookMerges {
            not_passed: runs.not_passed.or(of_all),
            default_branch,
            settings: None,
        };
        Ok((runs.has_open || is_open, known))
    }

    /// What GitHub says about all checks together, as [`runs::ended`] says it about the runs.
    /// The list of them need not say the same.
    fn all_checks(&self) -> (bool, Option<NotPassed>) {
        let commit = self.commits.nodes.first().map(|node| &node.commit);
        let rollup = commit
            .filter(|commit| commit.oid == self.head_ref_oid)
            .and_then(|commit| commit.status_check_rollup.as_ref());
        let not_passed = |ended: &str| NotPassed {
            workflow: None,
            ended: Some(in_words(ended)),
        };
        match rollup.map(|rollup| rollup.state.as_str()) {
            Some("PENDING" | "EXPECTED") => (true, None),
            None | Some("SUCCESS") => {
                let state = self.merge_state_status.as_str();
                (false, (state == "UNSTABLE").then(|| not_passed(state)))
            }
            Some(state) => (false, Some(not_passed(state))),
        }
    }
}

/// GitHub writes `STARTUP_FAILURE`.
fn in_words(name: &str) -> String {
    short_line(name).replace('_', " ").to_lowercase()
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

        let merge_queue = merge_queue(
            pull.is_merge_queue_enabled,
            pull.merge_queue_entry,
            pull.timeline_items.nodes.into_iter().next(),
            &pull.head_ref_oid,
        );
        let commit = pull.commits.nodes.into_iter().next();
        // The list can be behind the branch for a moment.
        let rollup = commit
            .filter(|node| node.commit.oid == pull.head_ref_oid)
            .and_then(|node| node.commit.status_check_rollup);
        let (mut has_checks_to_come, mut has_open_suite) = (false, false);
        let checks = rollup.map_or_default(|rollup| {
            has_checks_to_come = rollup.goes_on(Suite::is_of_actions);
            has_open_suite = rollup.goes_on(|_| true);
            rollup.checks(&mut has_more)
        });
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
            rules,
            checks_registered: !checks.is_empty(),
            had_time_for_checks: false,
            has_checks_to_come,
            has_open_suite,
            is_before_base_moved: false,
            base_now: None,
            if_nook_merges: None,
            checks,
            merge_queue,
        }
    }
}

/// GitHub says `BEHIND` only if the branch has to be up to date. A draft hides every rule but the
/// one about reviews, and a conflict or a failed check needs the user anyway.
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

/// `head` is the commit that was queued.
fn merge_queue(
    is_enabled: bool,
    entry: Option<Entry>,
    removed: Option<Removed>,
    head: &str,
) -> MergeQueue {
    let commit = head.to_owned();
    match (entry, removed) {
        (Some(Entry { id }), _) => MergeQueue::Queued { id, commit },
        _ if !is_enabled => MergeQueue::NoQueue,
        (None, Some(Removed { id, reason })) => match reason.as_deref() {
            Some("manual") => MergeQueue::TakenOutByPerson { id, commit },
            Some("merged") => MergeQueue::NotQueued,
            reason => {
                let reason = reason.map(|reason| short_line(reason).replace('_', " "));
                MergeQueue::TakenOut { id, commit, reason }
            }
        },
        (None, None) => MergeQueue::NotQueued,
    }
}

impl Suite {
    fn is_of_actions(&self) -> bool {
        is_of_actions(self.app.as_ref())
    }
}

fn is_of_actions(app: Option<&App>) -> bool {
    app.is_some_and(|app| app.slug == "github-actions")
}

impl Rollup {
    /// GitHub lists a job that needs others only once those have ended.
    fn goes_on(&self, counts: impl Fn(&Suite) -> bool) -> bool {
        self.contexts.nodes.iter().any(|context| match context {
            Context::CheckRun { check_suite, .. } => {
                check_suite.status != "COMPLETED" && counts(check_suite)
            }
            Context::StatusContext { .. } => false,
        })
    }

    fn checks(self, has_more: &mut bool) -> Vec<PullRequestCheck> {
        let mut is_cut = false;
        let listed = self.contexts.entries(&mut is_cut);
        *has_more |= is_cut;
        let mut checks: Vec<PullRequestCheck> = listed.into_iter().map(Context::check).collect();
        let has = |outcome| checks.iter().any(|check| check.outcome == outcome);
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
                proves_nothing: true,
                log: None,
            });
        }
        checks
    }
}

impl Context {
    fn check(self) -> PullRequestCheck {
        use PullRequestCheckOutcome::{Failed, Passed, Running};

        match self {
            Self::CheckRun {
                name,
                status,
                conclusion,
                database_id,
                details_url,
                check_suite,
            } => {
                let is_action = check_suite.is_of_actions();
                PullRequestCheck {
                    name,
                    outcome: match conclusion.as_deref() {
                        _ if status != "COMPLETED" => Running,
                        Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => Passed,
                        _ => Failed,
                    },
                    url: details_url,
                    job: database_id.filter(|_| is_action),
                    proves_nothing: conclusion.as_deref() != Some("SUCCESS"),
                    log: None,
                }
            }
            Self::StatusContext {
                context,
                state,
                target_url,
            } => PullRequestCheck {
                name: context,
                outcome: match state.as_str() {
                    "SUCCESS" => Passed,
                    "PENDING" | "EXPECTED" => Running,
                    _ => Failed,
                },
                url: target_url,
                job: None,
                proves_nothing: state != "SUCCESS",
                log: None,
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
    /// `None` if there is no text, as in most approvals.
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

/// Keeps at most [`LONGEST_COMMENT`] characters, and adds `…` if there were more.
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
