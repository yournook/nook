//! What GitHub says about a pull request of a task, and what of it needs the user.
//!
//! [`problems`] is the only place that decides whether a pull request needs the user.
//! The verdict of the task does not depend on it.

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::event::{Event, PullRequest, RecordedEvent, unix_millis};
use crate::pull_request::alike::tell_apart;
use crate::pull_request::base::BaseBranch;
use crate::pull_request::job::JobEnd;
use crate::pull_request::succession::{CheckSource, followed};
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
    /// Whether GitHub merges it by itself once its checks have passed: auto-merge is on, or it is in
    /// the merge queue. `None` if GitHub has not said it about `commit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_merge: Option<bool>,
    /// What the rules of the repository say about a merge of `commit`.
    pub rules: Rules,
    /// Whether GitHub has registered the checks of `commit`: it lists one, or it had
    /// [`CHECKS_REGISTERED_WITHIN`] to do so after the push, or after it first named a commit
    /// that Nook did not push. Until then, a commit without checks may only not have them
    /// yet.
    pub checks_registered: bool,
}

/// How long GitHub may take after a push to register the checks of the commit. One that
/// has none by then has none.
pub(crate) const CHECKS_REGISTERED_WITHIN: Duration = Duration::from_secs(120);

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
    /// Its name, on one line and not too long. No other check of the commit has the same.
    #[serde(deserialize_with = "crate::github::name")]
    pub name: String,
    /// The name that GitHub has for it, cleaned as `name` is, if another check of the commit
    /// has it too. `name` then also says which of them this is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alike: Option<String>,
    /// Who reports it, or `None` if that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<CheckSource>,
    /// How it ended, if it did.
    pub outcome: PullRequestCheckOutcome,
    /// Whether GitHub does not list it anymore, and it stays because it failed, see
    /// [`succession`](super::succession).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
    /// Its page, if it has one.
    #[serde(default, deserialize_with = "crate::github::address")]
    pub url: Option<String>,
    /// The number of the job on GitHub Actions, if it is one.
    pub job: Option<u64>,
    /// The file with the log of a job that did not succeed, once Nook has it.
    pub log: Option<PathBuf>,
    /// How the job ended if it did not succeed, once GitHub has told it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_end: Option<JobEnd>,
}

impl PullRequestCheck {
    /// Whether it failed on this commit before and runs again.
    pub(crate) fn runs_again(&self) -> bool {
        self.outcome == PullRequestCheckOutcome::RunningAgain
    }

    /// Whether it did not succeed, and its job can say more about that.
    pub(crate) fn lacks_job_end(&self) -> bool {
        self.outcome.counts_as_failed() && self.job.is_some() && self.job_end.is_none()
    }

    /// What is known about how it ended besides that it failed, or that this is not known.
    /// `None` if there is nothing to say.
    #[must_use]
    pub fn about_end(&self) -> Option<String> {
        if self.lacks_job_end() {
            return Some("Nook knows nothing more about how it ended".to_owned());
        }
        self.job_end.as_ref().and_then(JobEnd::told)
    }

    /// How often it was cut off on this commit, or 0 if it has another result now.
    #[must_use]
    pub fn times_cut_off(&self) -> usize {
        if self.outcome != PullRequestCheckOutcome::CutOff {
            return 0;
        }
        let before = self.job_end.as_ref();
        1 + before.map_or(0, |end| end.cut_off_before.len())
    }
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
    /// It failed, timed out, could not start, or needs an action.
    Failed,
    /// It ended without a result: its machine was stopped or never came, or another app than
    /// GitHub Actions says that it was cancelled or went stale. That does not say whose fault
    /// it is.
    #[serde(alias = "cancelled")]
    CutOff,
    /// The user had it run again, and GitHub does not show that yet.
    AskedAgain,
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
    /// What tells each failure and each request for changes from a later one that reads the same, such
    /// as the job of a check that failed again.
    pub(crate) fn what_is_wrong(&self) -> Vec<String> {
        let checks = self.checks.iter();
        let checks = checks.filter(|it| it.outcome.counts_as_failed() || it.times_cut_off() > 0);
        let checks = checks.map(|it| format!("{} {:?} {:?}", it.name, it.job, it.url));
        let reviews = self.reviews.iter();
        let reviews = reviews.filter(|it| it.verdict == ReviewVerdict::ChangesRequested);
        checks.chain(reviews.map(|it| it.id.clone())).collect()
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
        self.checks = followed(&before.checks, self.checks);
        // The end of a job does not change, so it is asked for once.
        for check in &mut self.checks {
            if check.lacks_job_end()
                && let Some(end) = { before.checks.iter() }
                    .find(|known| known.job == check.job)
                    .and_then(|known| known.job_end.clone())
            {
                // As in `take_job_ends`.
                if check.outcome == PullRequestCheckOutcome::Failed {
                    check.outcome = end.outcome();
                }
                check.job_end = Some(end);
            }
        }
        tell_apart(&mut self.checks);
        self
    }

    /// What is left of this status, which the `events` of the task say, after `commit` was pushed. The
    /// reviews that Nook knew while the branch was at another commit are answered. GitHub has decided
    /// nothing about the commit yet, unless it has named it already, because a person pushed it.
    pub(crate) fn after_push(mut self, commit: String, events: &[RecordedEvent]) -> Self {
        for review in &mut self.reviews {
            review.is_answered |= was_there_without(events, &review.id, &commit);
        }
        if self.commit == commit {
            return self;
        }
        self.before_checks(commit)
    }

    /// This status for `commit`, which GitHub does not know about yet.
    pub(crate) fn before_checks(self, commit: String) -> Self {
        Self {
            commit,
            mergeability: Mergeability::Unknown,
            checks: Vec::new(),
            // A push by somebody who must not merge turns it off.
            auto_merge: None,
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

/// Whether GitHub named the `review` while the branch was at another commit than `commit`, as far as
/// the `events` of the task say.
fn was_there_without(events: &[RecordedEvent], review: &str, commit: &str) -> bool {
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
    /// These checks failed.
    ChecksFailed(Vec<&'a str>),
    /// These checks ended without a result, each this many times on this commit.
    ChecksCutOff(Vec<&'a str>, usize),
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
            Self::ChecksCutOff(names, times) => {
                write!(f, "CI {}: {}", cut_off(*times), names.join(", "))
            }
        }
    }
}

/// What is said of a check that was cut off this many `times` on one commit. Only the second
/// time is a reason to think of the code.
#[must_use]
pub fn cut_off(times: usize) -> String {
    if times < 2 {
        "cut off, no result".to_owned()
    } else {
        format!("cut off {times} times, maybe by the code")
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
    let shown = status.shown_checks();
    let names = |is: &dyn Fn(&PullRequestCheck) -> bool| {
        let mut names: Vec<&str> = Vec::new();
        for &(name, _) in shown.iter().filter(|(_, check)| is(check)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    };
    // Those that failed may only have failed because of one that was cut off, so they come
    // last. What was cut off most often is the most likely to be cut off again.
    let times = status.checks.iter().map(PullRequestCheck::times_cut_off);
    let mut times: Vec<usize> = times.collect();
    times.sort_unstable_by(|one, other| other.cmp(one));
    times.dedup();
    for times in times.into_iter().filter(|&times| times > 0) {
        let cut_off = names(&|check| check.times_cut_off() == times);
        found.push(Problem::ChecksCutOff(cut_off, times));
    }
    let failed = names(&|check| check.outcome.counts_as_failed());
    if !failed.is_empty() {
        found.push(Problem::ChecksFailed(failed));
    }
    found
}
