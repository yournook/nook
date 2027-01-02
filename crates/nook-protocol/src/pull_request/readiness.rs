//! [`readiness`] is the only place that decides whether a pull request can be merged now. The card,
//! the details, and `nook status` all say it in the words of [`Open`].
//!
//! GitHub can name another commit than the one that Nook pushed last, because it has not noticed
//! that push yet, or because somebody else pushed. [`was_there_before_the_last_push`] tells the two
//! apart when the answer arrives. A status that is recorded with another commit is therefore always
//! about commits that Nook did not push.

use std::fmt;

use super::status::{
    Mergeability, Problem, PullRequestCheckOutcome, PullRequestState, PullRequestStatus, Rules,
    problems,
};
use nook_words::{list, say};

use crate::event::{Event, PullRequest, RecordedEvent};
use crate::task::TaskState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness<'a> {
    /// No pull request has the last commit of the task, or the task is not Passed.
    NotPushed,
    /// The most important reason first.
    NeedsYou(Vec<Problem<'a>>),
    Open(Open),
    Merged,
}

/// It needs nothing of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// Commits that Nook did not push, so no gate checked them. GitHub may merge them, but Nook
    /// does not.
    pub has_other_commits: bool,
    pub checks: Checks,
    /// What else stops a merge, in words.
    pub stops: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    Run,
    /// GitHub has not decided yet about the last commit.
    Undecided,
    /// GitHub runs them once more in the merge queue before it merges.
    Queued,
    Passed,
    None,
}

impl Open {
    #[must_use]
    pub fn can_be_merged(&self) -> bool {
        !self.has_other_commits
            && self.stops.is_empty()
            && matches!(self.checks, Checks::Passed | Checks::None)
    }

    #[must_use]
    pub fn waits(&self) -> bool {
        matches!(
            self.checks,
            Checks::Run | Checks::Undecided | Checks::Queued
        )
    }
}

impl fmt::Display for Open {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let checks = match self.checks {
            Checks::Run => Some(say!("▸ checks run")),
            Checks::Undecided => Some(say!("▸ waits for GitHub")),
            Checks::Queued => Some(say!("▸ in the merge queue")),
            _ if self.can_be_merged() => Some(say!("✓ ready to merge")),
            Checks::Passed => Some(say!("✓ checks passed")),
            Checks::None => None,
        };
        // The checks are those of the other commits, and a narrow card cuts the end.
        let other = self.has_other_commits.then(|| say!("has other commits"));
        let stops = self.stops.iter().map(String::as_str);
        f.write_str(&list(other.into_iter().chain(checks).chain(stops)))
    }
}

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

/// How far it is if nothing is wrong with it.
pub(super) fn if_open(pull_request: &PullRequest, status: &PullRequestStatus) -> Open {
    let mut checks = status.checks.iter();
    let runs = status.has_checks_to_come
        || checks.any(|check| check.outcome == PullRequestCheckOutcome::Running);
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
        Rules::NeedsApproval => Some(say!("needs an approval").to_owned()),
        // The merge queue brings it up to date.
        Rules::Behind if status.has_merge_queue() => None,
        Rules::Behind => Some(say!("behind {base}", base = status.base)),
        // A check that is required and runs blocks it too, and is shown as running.
        Rules::Blocked if !matches!(checks, Checks::Run | Checks::Queued) => {
            Some(say!("blocked by a rule").to_owned())
        }
        Rules::Unknown | Rules::Met | Rules::Blocked => None,
    };
    let draft = status.is_draft.then(|| say!("draft").to_owned());
    Open {
        has_other_commits: has_other_commits(pull_request, status),
        checks,
        stops: draft.into_iter().chain(rule).collect(),
    }
}

fn has_other_commits(pull_request: &PullRequest, status: &PullRequestStatus) -> bool {
    status.state == PullRequestState::Open && status.commit != pull_request.commit
}

/// What the user has to know about commits that Nook did not push, and what they can do unless
/// something is wrong with the pull request.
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
        Readiness::Open(_) => Some(say!("no gate checked them, so merge it on GitHub")),
        Readiness::NeedsYou(_) => Some(say!("no gate checked them")),
        Readiness::NotPushed | Readiness::Merged => None,
    }
}

/// Whether Nook pushed `commit`, or GitHub named it last, before the last push of Nook, as far as
/// the `events` say.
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
