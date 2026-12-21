use std::path::PathBuf;

use crate::task::TaskId;

/// An error about what the agent or a check did to the worktree of a task.
#[derive(Debug, thiserror::Error)]
pub enum TaskGitError {
    /// The worktree of a task that was to run again is gone, or is no longer one of
    /// the repository.
    #[error(
        "the worktree {} of task {id} is gone, or is no longer a worktree of this repository, so \
         the task cannot run again",
        path.display()
    )]
    WorktreeGone { id: TaskId, path: PathBuf },
    /// The worktree was left on another branch, or on none.
    #[error(
        "the worktree is on {}, not on the task's branch {branch:?}",
        .head.as_deref().unwrap_or("a detached HEAD")
    )]
    NotOnTaskBranch {
        branch: String,
        head: Option<String>,
    },
    /// An earlier check changed Git settings that decide what Git says about the worktree.
    #[error("Git settings changed since the agent started: {changes}")]
    SettingsChanged { changes: String },
    /// The agent left a repository of its own in the worktree.
    #[error(
        "{} is a git repository of its own, so its files would not be in the \
         commit; add a submodule to the base branch first",
        path.display()
    )]
    NestedRepository { path: PathBuf },
    /// The worktree holds something else than the commit to verify.
    #[error(
        "the worktree does not match the commit {commit}, so a result would not \
         belong to it (ignore the files that a check writes):\n{changes}"
    )]
    WorktreeChanged { commit: String, changes: String },
}
