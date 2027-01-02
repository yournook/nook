use serde::{Deserialize, Serialize};

use crate::Error;
use crate::task::{Task, TaskState};

pub use base::BaseBranch;
pub use by_nook::{ByNook, FromOthers, Held, Merging, Never, Wait, skips_ci};
pub use closing::{YOU_DECIDE, you_decide};
pub use end::{MergeMethod, MergePlan, MergeTarget, no_open_pull_request};
pub use merger::{
    HeldFor, HoldChange, MergeHold, MergeReport, MergedBy, Merger, Why, WhyKind,
    command_to_release, numbers_of,
};
pub use queue::MergeQueue;
pub use readiness::{
    Checks, Open, Readiness, about_other_commits, readiness, was_there_before_the_last_push,
};
pub use status::{
    BaseChecks, BaseNow, Comment, Conflict, DefaultBranch, IfNookMerges, Mergeability, NotPassed,
    Problem, PullRequestCheck, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    PullRequestUnreachable, Review, ReviewVerdict, Rules, SettingsThere, problems, reviews_said,
};

mod base;
pub mod by_nook;
pub mod closing;
pub mod end;
pub mod event;
pub mod merger;
mod queue;
mod readiness;
pub mod status;

/// The user confirms it before a push.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// As `owner/name`.
    pub repository: String,
    pub base: String,
    /// The one that the gates ran on.
    pub commit: String,
    /// `None` if one will be opened.
    pub pull_request: Option<u64>,
    /// Why it is too early: an earlier task whose changes the branch has is not merged, or has
    /// other ones now. The user can insist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub target: Target,
    pub branch: String,
    /// How many GitHub does not have yet, as far as the repository knows.
    pub commits: u64,
    /// How many of them were on the base branch already.
    pub from_base: u64,
    pub title: String,
    pub body: String,
}

impl Task {
    /// The commit of the task that its pull request lacks. One that was closed without a merge
    /// lacks every commit, because another one can take its place.
    pub fn commit_to_push(&self) -> Result<&str, Error> {
        let (id, state) = (self.id, self.state);
        if state != TaskState::Passed {
            return Err(Error::other(format!(
                "task {id} is {state}, and only a passed task gets a pull request"
            )));
        }
        let commit = self.commit.as_deref().ok_or_else(|| {
            Error::other(format!(
                "task {id} changed nothing, so there is nothing for a pull request"
            ))
        })?;
        let status = self.pull_request_status.as_ref();
        let is_closed = status.is_some_and(|status| status.state == PullRequestState::Closed);
        match &self.pull_request {
            Some(pull_request) if pull_request.commit == commit && !is_closed => {
                Err(Error::other(format!(
                    "pull request #{} already has every commit of task {id}",
                    pull_request.number
                )))
            }
            _ => Ok(commit),
        }
    }
}

/// Whether no pull request has the commit that passed, and no push of it failed for good.
#[must_use]
pub fn lacks_commit(task: &Task) -> bool {
    let pull_request = task.pull_request.as_ref();
    let pushed = pull_request.map(|pull_request| &pull_request.commit);
    task.state == TaskState::Passed
        && { task.push_failed.as_ref() }.is_none_or(|failed| failed.tries_again)
        && task.commit.is_some()
        && task.commit.as_ref() != pushed
}

#[cfg(test)]
mod tests;
