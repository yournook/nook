//! What GitHub says about a pull request of a task, and what of it needs the user.
//!
//! [`problems`] is the only place that decides whether a pull request needs the user.
//! The verdict of the task does not depend on it.

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;
use crate::event::{PullRequest, unix_millis};
use crate::store::{set_column, to_json};
use crate::subscription::TaskOverview;
use crate::task::{TaskId, TaskState};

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
    pub base: String,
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
    /// Whether it is a draft, which GitHub does not merge. False for one that was recorded
    /// before this field.
    #[serde(default)]
    pub is_draft: bool,
    /// What the rules of the repository say about a merge of `commit`.
    #[serde(default)]
    pub rules: Rules,
    /// Whether GitHub has registered the checks of `commit`: it lists one, or it had
    /// [`CHECKS_REGISTERED_WITHIN`] to do so after the push, or after it first named a commit
    /// that Nook did not push. Until then, a commit without checks may only not have them
    /// yet.
    #[serde(default)]
    pub checks_registered: bool,
}

/// How long GitHub may take after a push to register the checks of the commit. One that
/// has none by then has none.
pub(crate) const CHECKS_REGISTERED_WITHIN: Duration = Duration::from_secs(120);

/// What the rules of a repository say about merging a pull request, apart from its checks
/// and conflicts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rules {
    /// GitHub has not decided yet, or was not asked about it.
    #[default]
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
    pub files: Option<Vec<String>>,
}

/// A check of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestCheck {
    /// Its name.
    pub name: String,
    /// How it ended, if it did.
    pub outcome: PullRequestCheckOutcome,
    /// Its page, if it has one.
    pub url: Option<String>,
    /// The number of the job on GitHub Actions, if it is one.
    pub job: Option<u64>,
    /// The file with the log of a failed job, once Nook has it.
    pub log: Option<PathBuf>,
}

/// How a check of a pull request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestCheckOutcome {
    /// It waits or runs.
    Running,
    /// It failed on this commit before and runs again.
    RunningAgain,
    /// It passed, was skipped, or does not say.
    Passed,
    /// It failed, was cancelled, or needs an action.
    Failed,
}

impl PullRequestCheckOutcome {
    /// Whether it failed and has not passed since.
    #[must_use]
    pub fn counts_as_failed(self) -> bool {
        matches!(self, Self::Failed | Self::RunningAgain)
    }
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
    /// Whether Nook pushed another commit after it knew this review.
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
    pub path: Option<String>,
    /// The line in the file, unless the line is gone.
    pub line: Option<u64>,
    /// Its text. A long one ends with `…`.
    pub body: String,
    /// Whether its author belongs to the repository: its owner, a member of its
    /// organization, or a collaborator. False for one that was recorded before this field.
    #[serde(default)]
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

impl PullRequestUnreachable {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview {
            overview.pull_request_unreachable = Some(self);
        }
    }

    /// Changes the row of the task `id`.
    pub(crate) fn apply_to_table(&self, conn: &Connection, id: TaskId) -> rusqlite::Result<()> {
        set_column(conn, id, "pull_request_unreachable", self)
    }
}

impl PullRequestStatus {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview {
            overview.pull_request_status = Some(self);
            overview.pull_request_unreachable = None;
        }
    }

    /// Changes the row of the task `id`.
    pub(crate) fn apply_to_table(&self, conn: &Connection, id: TaskId) -> rusqlite::Result<()> {
        let status = to_json(self)?;
        conn.execute(
            "UPDATE tasks SET pull_request_status = ?2, pull_request_unreachable = NULL \
             WHERE id = ?1",
            params![id, status],
        )?;
        Ok(())
    }

    /// This answer of GitHub with what is known from `before`, an earlier status. What
    /// GitHub decided about the same commit holds until it decides again, so that a task
    /// stays where it is meanwhile.
    pub(crate) fn after(mut self, before: &Self) -> Self {
        for review in &mut self.reviews {
            let known = before.reviews.iter().find(|known| known.id == review.id);
            review.is_answered = known.is_some_and(|known| known.is_answered);
        }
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
        for check in &mut self.checks {
            let failed_before = before
                .checks
                .iter()
                .any(|known| known.name == check.name && known.outcome.counts_as_failed());
            if check.outcome == PullRequestCheckOutcome::Running && failed_before {
                check.outcome = PullRequestCheckOutcome::RunningAgain;
            }
        }
        self
    }

    /// What is left of this status after Nook pushed `commit`: GitHub has decided nothing
    /// about it yet, and the changes that were requested are answered.
    pub(crate) fn after_push(self, commit: String) -> Self {
        let mut pushed = self.before_checks(commit);
        for review in &mut pushed.reviews {
            review.is_answered = true;
        }
        pushed
    }

    /// This status for `commit`, which GitHub does not know about yet.
    pub(crate) fn before_checks(self, commit: String) -> Self {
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
    pub(crate) fn settle_checks(&mut self, since: SystemTime, now: SystemTime) {
        let waited = now.duration_since(since).unwrap_or_default();
        if waited >= CHECKS_REGISTERED_WITHIN {
            self.checks_registered = true;
        }
    }
}

/// Why a pull request needs the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem<'a> {
    /// It was closed without a merge.
    Closed,
    /// It was merged, but the task is still open.
    Merged,
    /// It conflicts with this base branch.
    Conflict(&'a str),
    /// These people request changes.
    ChangesRequested(Vec<&'a str>),
    /// These checks failed.
    ChecksFailed(Vec<&'a str>),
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
        }
    }
}

/// Why `pull_request` needs the user, with the most important reason first. `commit` is
/// that of the task. What GitHub says about an older commit does not count, and a closed task
/// needs nobody.
pub(crate) fn problems<'a>(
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
    let failed = status
        .checks
        .iter()
        .filter(|check| check.outcome.counts_as_failed());
    let mut names: Vec<&str> = Vec::new();
    for check in failed {
        if !names.contains(&check.name.as_str()) {
            names.push(&check.name);
        }
    }
    if !names.is_empty() {
        found.push(Problem::ChecksFailed(names));
    }
    found
}
