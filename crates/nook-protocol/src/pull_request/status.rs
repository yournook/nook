//! What GitHub says about a pull request of a task, and what of it needs the user.
//!
//! [`problems`] is the only place that decides whether a pull request needs the user.
//! The verdict of the task does not depend on it.

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::event::{Event, PullRequest, RecordedEvent, unix_millis};
use crate::pull_request::base::BaseBranch;
use crate::pull_request::queue::MergeQueue;
use crate::task::TaskState;

/// A pull request as GitHub told it last.
///
/// The data of [`Event::PullRequestObserved`]. GitHub told something new about the pull
/// request of the task.
///
/// The text in it can be from anyone who can write to the pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestStatus {
    /// Whether it is open.
    pub state: PullRequestState,
    /// The last commit on its branch on GitHub.
    pub commit: String,
    /// The branch that it is to be merged into.
    pub base: BaseBranch,
    /// The last commit of that branch on GitHub, or `None` if the branch is gone. Nook
    /// compares a task that merged the branch with the part of it that is in here.
    pub base_commit: Option<String>,
    /// Whether it can be merged without a conflict.
    pub mergeability: Mergeability,
    /// The checks of `commit`. Both check runs and commit statuses are in it.
    pub checks: Vec<PullRequestCheck>,
    /// The last approval or request for changes of each person who can write to the
    /// repository.
    pub reviews: Vec<Review>,
    /// The comments of the reviews, those on lines that nobody has resolved yet, and the
    /// last ones of the conversation.
    pub comments: Vec<Comment>,
    /// Whether GitHub has more checks, reviews, or comments than were asked for.
    pub has_more: bool,
    /// Whether it is a draft, which GitHub does not merge.
    pub is_draft: bool,
    /// What the rules of the repository say about a merge of `commit`.
    pub rules: Rules,
    /// Whether GitHub has registered the checks of `commit`: it lists one, or it had
    /// [`CHECKS_REGISTERED_WITHIN`] to do so after the push, or after it first named a commit
    /// that Nook did not push. Until then, a commit without checks may only not have them
    /// yet.
    pub checks_registered: bool,
    /// Where it is in the merge queue of its base branch.
    pub merge_queue: MergeQueue,
}

/// How long GitHub may take after a push to register the checks of the commit. One that
/// has none by then has none.
pub const CHECKS_REGISTERED_WITHIN: Duration = Duration::from_secs(120);

/// What the rules of a repository say about merging a pull request, apart from its checks
/// and conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rules {
    /// GitHub has not decided yet.
    Unknown,
    /// None of them stops the merge.
    Met,
    /// An approval is missing that the repository requires.
    NeedsApproval,
    /// The repository requires the branch to be up to date with its base, and it is behind.
    Behind,
    /// Another rule stops it, such as a check that is required and has not passed.
    Blocked,
}

/// Whether a pull request is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    /// It is open.
    Open,
    /// It was merged, in whatever way.
    Merged,
    /// It was closed without a merge.
    Closed,
}

/// Whether a pull request can be merged without a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Mergeability {
    /// GitHub has not decided yet.
    Unknown,
    /// It can be merged.
    Clean,
    /// It conflicts with its base.
    Conflict(Conflict),
}

/// What a pull request conflicts with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    /// The commit of the base branch that has to be merged. The repository has it if
    /// `files` is there.
    pub base_commit: String,
    /// The files in conflict, or `None` as long as Nook could not find them out.
    #[serde(default, deserialize_with = "crate::github::some_files")]
    pub files: Option<Vec<String>>,
}

/// A check of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestCheck {
    /// Its name, on one line and not too long.
    #[serde(deserialize_with = "crate::github::name")]
    pub name: String,
    /// How it ended, if it did.
    pub outcome: PullRequestCheckOutcome,
    /// Its page, if it has one.
    #[serde(default, deserialize_with = "crate::github::address")]
    pub url: Option<String>,
    /// The number of the job on GitHub Actions, if it is one.
    pub job: Option<u64>,
    /// The file with the log of a job that did not succeed, once Nook has it.
    pub log: Option<PathBuf>,
}

/// How a check of a pull request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestCheckOutcome {
    /// It waits or runs.
    Running,
    /// It passed, was skipped, or does not say.
    Passed,
    /// It ended in any other way: it failed, timed out, was cancelled, could not start, or needs an
    /// action.
    Failed,
}

/// What a person thinks of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// What GitHub calls it, which tells it from other reviews.
    pub id: String,
    /// The login of the person.
    pub author: String,
    /// What they think.
    pub verdict: ReviewVerdict,
    /// Whether another commit was pushed after Nook knew this review: by Nook, or by a person, once
    /// that commit has passed.
    pub is_answered: bool,
}

/// What `reviews` say, in words: who asks for changes, who did so before the last push, and
/// who approved.
#[must_use]
pub fn reviews_said(reviews: &[Review]) -> String {
    let names = |keep: &dyn Fn(&Review) -> bool| {
        let kept = reviews.iter().filter(|review| keep(review));
        let names: Vec<&str> = kept.map(|review| review.author.as_str()).collect();
        names.join(", ")
    };
    let requests = |review: &Review| review.verdict == ReviewVerdict::ChangesRequested;
    let waits = names(&|review| requests(review) && !review.is_answered);
    let answered = names(&|review| requests(review) && review.is_answered);
    let approved = names(&|review| review.verdict == ReviewVerdict::Approved);
    let mut parts = Vec::new();
    if !waits.is_empty() {
        parts.push(format!("changes requested by {waits}"));
    }
    if !answered.is_empty() {
        parts.push(format!(
            "changes requested by {answered}, before the last push"
        ));
    }
    if !approved.is_empty() {
        parts.push(format!("approved by {approved}"));
    }
    if parts.is_empty() {
        return "none yet".to_owned();
    }
    parts.join("; ")
}

/// What a review says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    /// The pull request can be merged.
    Approved,
    /// Something has to change first.
    ChangesRequested,
}

/// A comment on a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// The login of its author.
    pub author: String,
    /// The file that it is about, if it is about one.
    #[serde(default, deserialize_with = "crate::github::some_exact")]
    pub path: Option<String>,
    /// The line in the file, unless the line is gone.
    pub line: Option<u64>,
    /// Its text. A long one ends with `…`.
    pub body: String,
    /// Whether its author belongs to the repository: its owner, a member of its
    /// organization, or a collaborator.
    pub by_member: bool,
}

/// Why the status of a pull request is old. Recorded when asking GitHub begins to fail.
///
/// The data of [`Event::PullRequestUnreachable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestUnreachable {
    /// When GitHub last answered, in milliseconds since the epoch.
    #[serde(rename = "last_answer_ms", with = "unix_millis")]
    pub last_answer: SystemTime,
    /// Why it does not answer.
    pub detail: String,
}

impl PullRequestStatus {
    /// This answer of GitHub with what is known from `before`, an earlier status. What
    /// GitHub decided about the same commit holds until it decides again, so that a task
    /// stays where it is meanwhile.
    #[must_use]
    pub fn after(mut self, before: &Self) -> Self {
        for review in &mut self.reviews {
            let known = before.reviews.iter().find(|known| known.id == review.id);
            review.is_answered = known.is_some_and(|known| known.is_answered);
        }
        self.remember_queued(before);
        if self.commit != before.commit {
            return self;
        }
        if self.mergeability == Mergeability::Unknown {
            self.mergeability = before.mergeability.clone();
        }
        if self.rules == Rules::Unknown {
            self.rules = before.rules;
        }
        self.checks_registered |= before.checks_registered;
        self
    }

    /// What is left of this status, which the `events` of the task say, after `commit` was pushed. The
    /// reviews that Nook knew while the branch was at another commit are answered. GitHub has decided
    /// nothing about the commit yet, unless it has named it already, because a person pushed it.
    #[must_use]
    pub fn after_push(mut self, commit: String, events: &[RecordedEvent]) -> Self {
        for review in &mut self.reviews {
            review.is_answered |= was_there_without(events, &review.id, &commit);
        }
        if self.commit == commit {
            return self;
        }
        self.before_checks(commit)
    }

    /// This status for `commit`, which GitHub does not know about yet.
    #[must_use]
    pub fn before_checks(self, commit: String) -> Self {
        Self {
            commit,
            mergeability: Mergeability::Unknown,
            checks: Vec::new(),
            rules: Rules::Unknown,
            checks_registered: false,
            ..self
        }
    }

    /// Counts the checks of the commit as registered if GitHub had long enough for it
    /// between `since`, when it got the commit as far as Nook knows, and `now`.
    pub fn settle_checks(&mut self, since: SystemTime, now: SystemTime) {
        let waited = now.duration_since(since).unwrap_or_default();
        if waited >= CHECKS_REGISTERED_WITHIN {
            self.checks_registered = true;
        }
    }
}

/// Whether GitHub named the `review` while the branch was at another commit than `commit`, as far as
/// the `events` of the task say.
#[must_use]
pub fn was_there_without(events: &[RecordedEvent], review: &str, commit: &str) -> bool {
    events.iter().any(|recorded| match &recorded.event {
        Event::PullRequestObserved(status) => {
            status.commit != commit && status.reviews.iter().any(|known| known.id == review)
        }
        _ => false,
    })
}

/// Why a pull request needs the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem<'a> {
    /// It was closed without a merge.
    Closed,
    /// It was merged, but the task is still open.
    Merged,
    /// It conflicts with this base branch.
    Conflict(&'a BaseBranch),
    /// These people request changes.
    ChangesRequested(Vec<&'a str>),
    /// These checks failed. Several workflows can have a check of one name, which is then there for
    /// each of them.
    ChecksFailed(Vec<&'a str>),
    /// GitHub took this commit out of the merge queue, for this reason if it named one.
    TakenOutOfQueue(Option<&'a str>),
}

/// What the card of a task says after the number of the pull request.
impl fmt::Display for Problem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("was closed without a merge"),
            Self::Merged => f.write_str("was merged, but the task is open"),
            Self::Conflict(base) => write!(f, "conflicts with {base}"),
            Self::ChangesRequested(_) => f.write_str("changes requested"),
            Self::ChecksFailed(names) => write!(f, "CI failed: {}", names.join(", ")),
            Self::TakenOutOfQueue(reason) => {
                f.write_str("was taken out of the merge queue")?;
                reason.map_or(Ok(()), |reason| write!(f, ": {reason}"))
            }
        }
    }
}

/// Why `pull_request` needs the user, with the most important reason first. `commit` is
/// that of the task. What GitHub says about an older commit does not count, and a closed task
/// needs nobody.
#[must_use]
pub fn problems<'a>(
    state: TaskState,
    commit: Option<&str>,
    pull_request: Option<&PullRequest>,
    status: Option<&'a PullRequestStatus>,
) -> Vec<Problem<'a>> {
    let (Some(pull_request), Some(status), false) = (pull_request, status, state.is_closed())
    else {
        return Vec::new();
    };
    match status.state {
        PullRequestState::Merged => return vec![Problem::Merged],
        PullRequestState::Closed => return vec![Problem::Closed],
        PullRequestState::Open => {}
    }
    if commit.is_some_and(|commit| commit != pull_request.commit) {
        return Vec::new();
    }
    let mut found = Vec::new();
    if matches!(status.mergeability, Mergeability::Conflict(_)) {
        found.push(Problem::Conflict(&status.base));
    }
    let requests = status
        .reviews
        .iter()
        .filter(|review| review.verdict == ReviewVerdict::ChangesRequested && !review.is_answered);
    let by: Vec<&str> = requests.map(|review| review.author.as_str()).collect();
    if !by.is_empty() {
        found.push(Problem::ChangesRequested(by));
    }
    let failed = { status.checks.iter() }
        .filter(|check| check.outcome == PullRequestCheckOutcome::Failed)
        .map(|check| check.name.as_str());
    let failed: Vec<&str> = failed.collect();
    if !failed.is_empty() {
        found.push(Problem::ChecksFailed(failed));
    }
    if let MergeQueue::TakenOut { commit, reason, .. } = &status.merge_queue
        && *commit == status.commit
    {
        found.push(Problem::TakenOutOfQueue(reason.as_deref()));
    }
    found
}
