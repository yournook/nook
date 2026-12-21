use crate::Error;
use crate::task::{TaskId, TaskState};

/// An error about the pull request of a task.
#[derive(Debug, thiserror::Error)]
pub enum PullRequestError {
    /// Only the changes of a Passed task are pushed.
    #[error("task {id} is {state}, and only a passed task gets a pull request")]
    NotPassed { id: TaskId, state: TaskState },
    /// There is nothing that a pull request could show.
    #[error("task {id} changed nothing, so there is nothing for a pull request")]
    NothingToPush { id: TaskId },
    /// Everything was pushed already.
    #[error("pull request #{number} already has every commit of task {id}")]
    PullRequestUpToDate { id: TaskId, number: u64 },
    /// The same task is being pushed for another request.
    #[error("task {id} is being pushed; try again when that is over")]
    PushInProgress { id: TaskId },
    /// The repository, the base branch, the commit, or the pull request is not the
    /// one that the user confirmed.
    #[error(
        "task {id} would go elsewhere than you confirmed, so nothing was pushed; look at it again"
    )]
    PushTargetChanged { id: TaskId },
    /// The title of a pull request is blank.
    #[error("a pull request needs a title")]
    MissingTitle,
    /// The pull request that new commits were to go to is closed or merged, and only
    /// the user decides about another one.
    #[error("pull request #{number} is not open anymore, so nothing was pushed")]
    PullRequestNotOpen { number: u64 },
    /// The task has no pull request that could be merged or closed.
    #[error("task {id} has no open pull request")]
    NoOpenPullRequest { id: TaskId },
    /// The pull request is open but waits for something, or needs the user.
    #[error("pull request #{number} cannot be merged now: {why}")]
    NotMergeable { number: u64, why: String },
    /// Somebody else pushed to the branch of the pull request, and Nook merges only what its
    /// gates checked.
    #[error("pull request #{number} has commits that no gate checked, so merge it at {url}")]
    OtherCommits { number: u64, url: String },
    /// The base branch, the commit, or the pull request is not the one that the user
    /// confirmed.
    #[error(
        "the pull request of task {id} is not as you confirmed it, so nothing was merged; look at it again"
    )]
    MergeTargetChanged { id: TaskId },
    /// GitHub refused to merge or to close a pull request.
    #[error("pull request #{number} was not {what}: {detail}")]
    PullRequestNotEnded {
        number: u64,
        /// `merged` or `closed`.
        what: &'static str,
        /// What GitHub said.
        detail: String,
    },
    /// Git could not push, or the other side refused.
    #[error("{branch} was not pushed, and nothing was forced: {detail}")]
    PushFailed { branch: String, detail: String },
    /// The push is done and the rest is not.
    #[error("{branch} was pushed, but no pull request was opened; try again to open it")]
    PullRequestNotOpened { branch: String, source: Box<Error> },
}
