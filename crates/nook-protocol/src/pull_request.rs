//! The pull request of a task: what is known about it, and what follows from that.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::task::{Task, TaskState};

pub use base::BaseBranch;
pub use closing::YOU_DECIDE;
pub use end::{MergeMethod, MergePlan, MergeTarget, no_open_pull_request};
pub use queue::MergeQueue;
pub use readiness::{
    Checks, Open, Readiness, about_other_commits, readiness, was_there_before_the_last_push,
};
pub use status::{
    Comment, Conflict, Mergeability, Problem, PullRequestCheck, PullRequestCheckOutcome,
    PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
    problems, reviews_said,
};

mod base;
pub mod closing;
pub mod end;
pub mod event;
mod queue;
mod readiness;
pub mod status;

/// Where a push goes and what it brings. The user confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// The repository on GitHub, as `owner/name`.
    pub repository: String,
    /// The branch that the pull request is to be merged into.
    pub base: String,
    /// The commit to push, which is the one that the gates ran on.
    pub commit: String,
    /// The open pull request of the branch, or `None` if one will be opened.
    pub pull_request: Option<u64>,
    /// Why it is too early, if it is: an earlier task whose changes the branch has is not
    /// merged, or has other ones now. The user can insist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early: Option<String>,
}

/// What opening a pull request for a task would do. The answer to
/// [`Request::PlanPullRequest`](crate::protocol::Request::PlanPullRequest).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// What the user has to confirm.
    pub target: Target,
    /// The branch that is pushed, under the same name.
    pub branch: String,
    /// How many commits GitHub does not have yet, as far as the repository knows.
    pub commits: u64,
    /// How many of them are not from the task but were on its base branch already.
    pub from_base: u64,
    /// The title of the open pull request, or one for a new pull request.
    pub title: String,
    /// The text that Nook writes into a new pull request.
    pub body: String,
}

impl Task {
    /// The commit that a pull request of the task lacks: one with changes that passed, and
    /// that Nook has not pushed to the pull request yet. One that was closed without a merge
    /// lacks every commit, because another one can take its place.
    ///
    /// # Errors
    ///
    /// Fails if the task is not Passed, if it changed nothing, and if its pull request has
    /// the commit.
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

/// Whether a commit of `task` passed that no pull request has, and no push of it failed for good.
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
