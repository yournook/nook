use crate::task::TaskId;

/// An error about a branch.
#[derive(Debug, thiserror::Error)]
pub enum BranchError {
    /// A local branch does not exist in the repository.
    #[error(
        "the local branch {branch:?} does not exist in this repository; if it is the \
         worktree.base of nook.toml or ~/.nook/nook.toml, change it there"
    )]
    BranchNotFound { branch: String },
    /// No default branch could be determined for the repository.
    #[error(
        "could not determine the default branch: none of origin/HEAD, \
         init.defaultBranch, main or master exists as a local branch"
    )]
    DefaultBranchNotFound,
    /// The branch of a task no longer points to the commit that was checked.
    #[error(
        "the branch {branch:?} of task {id} points to {current}, but the commit that was checked is \
         {checked}, so the task was not {action}"
    )]
    BranchMoved {
        id: TaskId,
        branch: String,
        checked: String,
        current: String,
        /// What was refused, in the past tense: `approved`, `rechecked`, or `pushed`.
        action: &'static str,
    },
    /// The text is not usable as the name of a task's branch.
    #[error("{branch:?} is not a valid branch name")]
    InvalidBranchName { branch: String },
}
