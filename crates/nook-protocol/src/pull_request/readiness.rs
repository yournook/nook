//! Whether the pull request of a task can be merged now, and if not, why.
//!
//! [`readiness`] is the only place that decides it. The card, the details, and
//! `nook status` all say it in the words of [`Open`].
//!
//! GitHub can name another commit than the one that Nook pushed last. Either it has not
//! noticed that push yet, or somebody else pushed. The two are told apart when the answer
//! arrives, with the help of [`was_there_before_the_last_push`]. A status that is recorded
//! with another commit is therefore always about commits that Nook did not push.

use std::fmt;

use super::status::{
    Mergeability, Problem, PullRequestCheckOutcome, PullRequestState, PullRequestStatus, Rules,
    problems,
};
use crate::event::{Event, PullRequest, RecordedEvent};
use crate::task::TaskState;

/// How far the pull request of a task is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness<'a> {
    /// No pull request has the last commit of the task, or the task is not Passed: it works
    /// again, waits for the user, or was closed without a merge.
    NotPushed,
    /// It needs the user, with the most important reason first.
    NeedsYou(Vec<Problem<'a>>),
    /// It is open, and nothing is wrong with it.
    Open(Open),
    /// It was merged, and the task with it.
    Merged,
}

/// An open pull request that needs nothing of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// Whether its branch on GitHub has commits that Nook did not push, so no gate checked
    /// them. GitHub may merge it, but Nook does not.
    pub has_other_commits: bool,
    /// How its checks go.
    pub checks: Checks,
    /// What else stops a merge, in words.
    pub stops: Vec<String>,
}

/// How the checks of an open pull request go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    /// One of them runs.
    Run,
    /// GitHub has not decided yet about the last commit.
    Undecided,
    /// It is in the merge queue, where GitHub runs them once more before it merges.
    Queued,
    /// Every one passed or was skipped.
    Passed,
    /// The commit has none.
    None,
}

impl Open {
    /// Whether Nook can let GitHub merge it now.
    #[must_use]
    pub fn can_be_merged(&self) -> bool {
        !self.has_other_commits
            && self.stops.is_empty()
            && matches!(self.checks, Checks::Passed | Checks::None)
    }

    /// Whether GitHub has yet to decide something about it.
    #[must_use]
    pub fn waits(&self) -> bool {
        matches!(
            self.checks,
            Checks::Run | Checks::Undecided | Checks::Queued
        )
    }
}

/// What a card says about the pull request after its number.
impl fmt::Display for Open {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let checks = match self.checks {
            Checks::Run => Some("▸ checks run"),
            Checks::Undecided => Some("▸ waits for GitHub"),
            Checks::Queued => Some("▸ in the merge queue"),
            _ if self.can_be_merged() => Some("✓ ready to merge"),
            Checks::Passed => Some("✓ checks passed"),
            // It has no checks that could have passed.
            Checks::None => None,
        };
        // The checks are those of the other commits, and a narrow card cuts the end.
        let other = self.has_other_commits.then_some("has other commits");
        let stops = self.stops.iter().map(String::as_str);
        let words: Vec<&str> = other.into_iter().chain(checks).chain(stops).collect();
        f.write_str(&words.join(", "))
    }
}

/// How far `pull_request` is, from what GitHub said last. `commit` is that of the task.
#[must_use]
pub fn readiness<'a>(
    state: TaskState,
    commit: Option<&str>,
    pull_request: Option<&PullRequest>,
    status: Option<&'a PullRequestStatus>,
) -> Readiness<'a> {
    match state {
        TaskState::Merged => return Readiness::Merged,
        TaskState::Passed => {}
        _ => return Readiness::NotPushed,
    }
    let found = problems(state, commit, pull_request, status);
    if !found.is_empty() {
        return Readiness::NeedsYou(found);
    }
    let Some(pull_request) = pull_request else {
        return Readiness::NotPushed;
    };
    if commit.is_some_and(|commit| commit != pull_request.commit) {
        return Readiness::NotPushed;
    }
    // One that is closed or merged needs the user.
    Readiness::Open(status.map_or_else(
        || Open {
            has_other_commits: false,
            checks: Checks::Undecided,
            stops: Vec::new(),
        },
        |status| if_open(pull_request, status),
    ))
}

/// How far `pull_request` is if nothing is wrong with it.
pub(super) fn if_open(pull_request: &PullRequest, status: &PullRequestStatus) -> Open {
    let mut checks = status.checks.iter();
    let runs = checks.any(|check| check.outcome == PullRequestCheckOutcome::Running);
    let is_decided = status.checks_registered
        && status.mergeability != Mergeability::Unknown
        && status.rules != Rules::Unknown;
    let checks = if status.is_in_merge_queue() {
        Checks::Queued
    } else if runs {
        Checks::Run
    } else if !is_decided {
        Checks::Undecided
    } else if status.checks.is_empty() {
        Checks::None
    } else {
        Checks::Passed
    };
    let rule = match status.rules {
        Rules::NeedsApproval => Some("needs an approval".to_owned()),
        // The merge queue brings it up to date.
        Rules::Behind if status.has_merge_queue() => None,
        Rules::Behind => Some(format!("behind {}", status.base)),
        // A check that is required and runs blocks it too, and is shown as running.
        Rules::Blocked if !matches!(checks, Checks::Run | Checks::Queued) => {
            Some("blocked by a rule".to_owned())
        }
        Rules::Unknown | Rules::Met | Rules::Blocked => None,
    };
    let draft = status.is_draft.then(|| "draft".to_owned());
    Open {
        has_other_commits: has_other_commits(pull_request, status),
        checks,
        stops: draft.into_iter().chain(rule).collect(),
    }
}

/// Whether `pull_request` is open and its branch has commits that Nook did not push.
fn has_other_commits(pull_request: &PullRequest, status: &PullRequestStatus) -> bool {
    status.state == PullRequestState::Open && status.commit != pull_request.commit
}

/// What the user has to know about the commits of `pull_request` that Nook did not push, if
/// it has some, and what they can do unless something is wrong with it.
#[must_use]
pub fn about_other_commits(
    readiness: &Readiness<'_>,
    pull_request: Option<&PullRequest>,
    status: Option<&PullRequestStatus>,
) -> Option<&'static str> {
    if !has_other_commits(pull_request?, status?) {
        return None;
    }
    match readiness {
        Readiness::Open(_) => Some("no gate checked them, so merge it on GitHub"),
        Readiness::NeedsYou(_) => Some("no gate checked them"),
        Readiness::NotPushed | Readiness::Merged => None,
    }
}

/// Whether `commit` was on the branch on GitHub before the last push of Nook, as far as the
/// `events` of the task say: Nook pushed it, or GitHub named it last before that push.
#[must_use]
pub fn was_there_before_the_last_push(events: &[RecordedEvent], commit: &str) -> bool {
    let mut named = None;
    let mut named_before_push = None;
    for recorded in events {
        match &recorded.event {
            Event::PullRequestRecorded(pushed) if pushed.commit == commit => return true,
            Event::PullRequestRecorded(_) => named_before_push = named,
            Event::PullRequestObserved(status) => named = Some(status.commit.as_str()),
            _ => {}
        }
    }
    named_before_push == Some(commit)
}

#[cfg(test)]
mod tests;
