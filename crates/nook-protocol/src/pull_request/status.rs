//! [`problems`] is the only place that decides whether a pull request needs the user. The verdict
//! of the task does not depend on it.

use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::{Event, PullRequest, RecordedEvent, unix_millis};
use crate::pull_request::base::BaseBranch;
use crate::pull_request::queue::MergeQueue;
use crate::task::TaskState;

/// A pull request as GitHub told it last. The text in it can be from anyone who can write to the
/// pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the pull request"
)]
pub struct PullRequestStatus {
    pub state: PullRequestState,
    pub commit: String,
    pub base: BaseBranch,
    /// The last one of that branch on GitHub, or `None` if the branch is gone. Nook compares a task
    /// that merged the branch with the part of it that is in here.
    pub base_commit: Option<String>,
    pub mergeability: Mergeability,
    pub checks: Vec<PullRequestCheck>,
    /// The last one of each person who can write to the repository.
    pub reviews: Vec<Review>,
    /// Those of the reviews, those on lines that nobody has resolved yet, and the last ones of the
    /// conversation.
    pub comments: Vec<Comment>,
    /// Whether GitHub has more checks, reviews, or comments than were asked for.
    pub has_more: bool,
    pub is_draft: bool,
    /// What they say about a merge of `commit`.
    pub rules: Rules,
    /// GitHub lists a check of `commit`, or had [`CHECKS_REGISTERED_WITHIN`] to do so. Until then,
    /// a commit without checks may only not have them yet.
    pub checks_registered: bool,
    /// GitHub had [`CHECKS_REGISTERED_WITHIN`] for the checks of `commit`. One that only an app
    /// makes can appear after the others have passed.
    #[serde(default)]
    pub had_time_for_checks: bool,
    /// A check in the list belongs to a run of GitHub Actions that has not ended. Jobs that wait for
    /// others are in the list only once those have ended, so all that are in it can have passed
    /// before.
    #[serde(default)]
    pub has_checks_to_come: bool,
    /// The same for the checks of any app. Some never say that they have ended, so a person does
    /// not have to wait for it. If Nook may merge the pull request by itself, a run of GitHub
    /// Actions that has no job yet counts too.
    #[serde(default)]
    pub has_open_suite: bool,
    /// What `mergeability` and `rules` say is from before the base branch moved to `base_commit`.
    #[serde(default)]
    pub is_before_base_moved: bool,
    /// What the base branch has at `base_commit`, once Nook has looked.
    #[serde(default)]
    pub base_now: Option<BaseNow>,
    /// `None` unless Nook may merge the pull request by itself.
    #[serde(default)]
    pub if_nook_merges: Option<Box<IfNookMerges>>,
    pub merge_queue: MergeQueue,
}

/// What a person who merges sees for themselves, or has no use for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfNookMerges {
    /// Something did not end well, and `checks` need not have it.
    pub not_passed: Option<NotPassed>,
    /// `None` if the repository has none.
    pub default_branch: Option<DefaultBranch>,
    /// `None` until Nook has looked at `default_branch`.
    pub settings: Option<SettingsThere>,
}

/// A run of GitHub Actions can end without a job, such as one that waited for others and was
/// cancelled. Then no check shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotPassed {
    /// On one line. `None` if it is what GitHub says about all checks together, or if it does not
    /// say which workflow it was.
    pub workflow: Option<String>,
    /// In the words of GitHub, such as `startup failure`, on one line. `None` if it does not say.
    pub ended: Option<String>,
}

/// The one of the repository on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultBranch {
    pub name: String,
    pub commit: String,
}

/// Whether the default branch on GitHub has the settings that a run was made with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsThere {
    /// The commit that the run read its `nook.toml` from.
    pub commit: String,
    pub are_there: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseNow {
    pub checks: BaseChecks,
    /// The newest commit that it has in common with the last commit of the pull request. GitHub
    /// merges what was changed since that one. `None` if there is none, or more than one.
    pub merge_base: Option<String>,
}

/// Which files that let checks run on GitHub a branch has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseChecks {
    None,
    /// Workflows of GitHub Actions, and maybe others.
    Workflows,
    /// Only those of other services.
    Others,
}

/// How long GitHub may take after a push to register the checks. A commit that has none by then has
/// none.
pub const CHECKS_REGISTERED_WITHIN: Duration = Duration::from_secs(120);

/// What the rules of a repository say about a merge, apart from checks and conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rules {
    Unknown,
    Met,
    NeedsApproval,
    /// The repository requires the branch to be up to date with its base.
    Behind,
    /// Another rule stops it, such as a required check that has not passed.
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    /// In whatever way.
    Merged,
    /// Without a merge.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Mergeability {
    /// GitHub has not decided yet.
    Unknown,
    Clean,
    Conflict(Conflict),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    /// The one of the base branch that has to be merged. The repository has it if `files` is there.
    pub base_commit: String,
    /// `None` as long as Nook could not find them out.
    #[serde(default, deserialize_with = "crate::github::some_files")]
    pub files: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestCheck {
    /// On one line and not too long.
    #[serde(deserialize_with = "crate::github::name")]
    pub name: String,
    pub outcome: PullRequestCheckOutcome,
    #[serde(default, deserialize_with = "crate::github::address")]
    pub url: Option<String>,
    /// The number of the job on GitHub Actions, if it is one.
    pub job: Option<u64>,
    /// It was skipped, or ended without saying whether anything is right.
    #[serde(default)]
    pub proves_nothing: bool,
    /// The log of a job that did not succeed, once Nook has it.
    pub log: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestCheckOutcome {
    /// It waits or runs.
    Running,
    /// It passed, was skipped, or does not say.
    Passed,
    /// It failed, timed out, was cancelled, could not start, or needs an action.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub id: String,
    pub author: String,
    pub verdict: ReviewVerdict,
    /// Whether Nook pushed another commit after it knew this review, or a person did and that
    /// commit has passed.
    pub is_answered: bool,
}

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
        parts.push(say!("changes requested by {people}", people = waits));
    }
    if !answered.is_empty() {
        parts.push(say!(
            "changes requested by {people}, before the last push",
            people = answered
        ));
    }
    if !approved.is_empty() {
        parts.push(say!("approved by {people}", people = approved));
    }
    if parts.is_empty() {
        return say!("none yet").to_owned();
    }
    parts.join("; ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub author: String,
    #[serde(default, deserialize_with = "crate::github::some_exact")]
    pub path: Option<String>,
    /// `None` if the line is gone.
    pub line: Option<u64>,
    /// A long one ends with `…`.
    pub body: String,
    /// Whether its author is the owner of the repository, a member of its organization, or a
    /// collaborator.
    pub by_member: bool,
}

/// Recorded when asking GitHub begins to fail, so the status is old.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestUnreachable {
    /// In milliseconds since the epoch.
    #[serde(rename = "last_answer_ms", with = "unix_millis")]
    pub last_answer: SystemTime,
    pub detail: String,
}

impl PullRequestStatus {
    /// What GitHub decided about the same commit holds until it decides again, so that a task stays
    /// where it is meanwhile.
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
        let has_moved = self.base_commit != before.base_commit || before.is_before_base_moved;
        if self.mergeability == Mergeability::Unknown {
            self.mergeability = before.mergeability.clone();
            self.is_before_base_moved |= has_moved;
        }
        if self.rules == Rules::Unknown {
            self.rules = before.rules;
            self.is_before_base_moved |= has_moved;
        }
        self.checks_registered |= before.checks_registered;
        self.had_time_for_checks |= before.had_time_for_checks;
        if self.base_commit == before.base_commit {
            self.base_now = self.base_now.or_else(|| before.base_now.clone());
        }
        self
    }

    /// The reviews that Nook knew while the branch was at another commit are answered. GitHub has
    /// decided nothing about the commit yet, unless it has named it already, because a person
    /// pushed it.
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

    #[must_use]
    pub fn before_checks(self, commit: String) -> Self {
        Self {
            commit,
            mergeability: Mergeability::Unknown,
            checks: Vec::new(),
            rules: Rules::Unknown,
            checks_registered: false,
            had_time_for_checks: false,
            has_checks_to_come: false,
            has_open_suite: false,
            is_before_base_moved: false,
            base_now: None,
            if_nook_merges: None,
            ..self
        }
    }

    /// GitHub got the commit at `since`, as far as Nook knows.
    pub fn settle_checks(&mut self, since: SystemTime, now: SystemTime) {
        let waited = now.duration_since(since).unwrap_or_default();
        if waited >= CHECKS_REGISTERED_WITHIN {
            self.checks_registered = true;
            self.had_time_for_checks = true;
        }
    }
}

#[must_use]
pub fn was_there_without(events: &[RecordedEvent], review: &str, commit: &str) -> bool {
    events.iter().any(|recorded| match &recorded.event {
        Event::PullRequestObserved(status) => {
            status.commit != commit && status.reviews.iter().any(|known| known.id == review)
        }
        _ => false,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem<'a> {
    /// Without a merge.
    Closed,
    /// It was merged, but the task is still open.
    Merged,
    Conflict(&'a BaseBranch),
    ChangesRequested(Vec<&'a str>),
    /// Several workflows can have a check of one name, which is then there for each of them.
    ChecksFailed(Vec<&'a str>),
    /// GitHub took this commit out, for this reason if it named one.
    TakenOutOfQueue(Option<&'a str>),
}

impl fmt::Display for Problem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str(say!("was closed without a merge")),
            Self::Merged => f.write_str(say!("was merged, but the task is open")),
            Self::Conflict(base) => f.write_str(&say!("conflicts with {base}", base)),
            Self::ChangesRequested(_) => f.write_str(say!("changes requested")),
            Self::ChecksFailed(names) => {
                f.write_str(&say!("CI failed: {names}", names = names.join(", ")))
            }
            Self::TakenOutOfQueue(reason) => {
                f.write_str(say!("was taken out of the merge queue"))?;
                reason.map_or(Ok(()), |reason| write!(f, ": {reason}"))
            }
        }
    }
}

/// The most important reason first. What GitHub says about an older commit does not count, and a
/// closed task needs nobody.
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
