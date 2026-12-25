//! What a retry of a task starts from: the runs that it already had.
//!
//! A retry runs the agent again in the worktree of the task, on top of what is
//! there: the commits of earlier runs, and the changes that an agent or a person
//! left. The worktree is prepared again only if no run has finished preparing it.
//! A task that was dropped has only its branch, so it gets a new worktree from that.
//! The first run of a task is read in the same way, and finds nothing.

pub mod auto;
pub(crate) mod event;
pub(crate) mod opening;
pub(crate) mod output;
pub(crate) mod rule;

use std::path::{Path, PathBuf};

use crate::Error;
use crate::branch::resolve_branch;
use crate::config::LoadedConfig;
use crate::git::git;
use crate::prepared;
use crate::task::history::{History, Readiness};
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
use crate::worktree::has_worktree;

/// What a run starts from in the repository.
#[derive(Debug)]
pub(crate) enum Found {
    /// No run has created a branch or a worktree yet.
    Nothing,
    /// The worktree that an earlier run left.
    Worktree {
        /// The commit that the branch started at.
        base_commit: String,
    },
    /// Only the branch, because the worktree was removed when the task was dropped.
    Branch {
        /// The commit that the branch started at.
        base_commit: String,
    },
}

impl History {
    /// Whether the worktree can be used as it is.
    pub(crate) fn is_ready(&self) -> bool {
        self.readiness == Readiness::Ready
    }

    /// Whether it is recorded that nook made a worktree which it has not removed since. If not,
    /// what is at the path of the worktree can be somebody else's.
    pub(crate) fn has_recorded_worktree(&self) -> bool {
        self.base_commit.is_some() && self.readiness != Readiness::Removed
    }

    /// `loaded` with the settings that say what is in the worktree: those that it
    /// was prepared with, or else those of `loaded` with the files and links that
    /// an unfinished preparation left. Those must not be committed either.
    pub(crate) fn settings(&self, loaded: &LoadedConfig) -> LoadedConfig {
        let mut loaded = loaded.clone();
        let current = &mut loaded.config.worktree;
        if self.is_ready() {
            if let Some(worktree) = self.worktree() {
                current.clone_from(worktree);
            }
        } else if let Some(placed) = &self.placed {
            prepared::add_paths(current, placed);
        }
        loaded
    }

    /// Finds what a run that is over left: the worktree, or only the branch if the
    /// task was dropped since.
    ///
    /// `repo` is any path inside the repository, `index` as for [`TaskGit::open`],
    /// and `base` the branch that a task starts from now. The caller holds the
    /// [`ProjectLock`](crate::lock::ProjectLock).
    ///
    /// # Errors
    ///
    /// Fails as [`TaskGit::reopen`] does, among other things if the worktree is gone, if
    /// another branch or none is checked out, and if the task branch is gone.
    pub(crate) fn find_worktree(
        &self,
        repo: &Path,
        task: &Task,
        index: PathBuf,
        base: &str,
    ) -> Result<Found, Error> {
        let is_listed = has_worktree(repo, task)?;
        if let Some(base_commit) = &self.base_commit
            && self.readiness == Readiness::Removed
            && !is_listed
        {
            return match resolve_branch(repo, &task.branch) {
                Ok(_) => Ok(Found::Branch {
                    base_commit: base_commit.clone(),
                }),
                Err(Error::BranchNotFound { branch }) => Err(Error::other(format!(
                    "the branch {branch:?} of the dropped task {} is gone, so the task cannot run \
                     again",
                    task.id
                ))),
                Err(error) => Err(error),
            };
        }
        if !(self.base_commit.is_some() || self.is_ready() || is_listed) {
            return Ok(Found::Nothing);
        }
        TaskGit::reopen(task.id, repo, &task.worktree, index)?.ensure_on_branch(&task.branch)?;
        let head = resolve_branch(repo, &task.branch)?;
        if let Some(commit) = &self.base_commit {
            return Ok(Found::Worktree {
                base_commit: commit.clone(),
            });
        }
        // Not recorded, because the daemon was killed right after it had created the
        // worktree.
        let base_head = resolve_branch(repo, base)?;
        git(repo, ["merge-base", &head, &base_head])
            .line()?
            .map(|base_commit| Found::Worktree { base_commit })
            .ok_or_else(|| {
                Error::git(
                    &format!("merge-base {head} {base_head}"),
                    "the branches have no common commit",
                )
            })
    }
}

/// Fails unless the agent of `task` may run again: the task failed, ended in an
/// error, or was dropped.
///
/// # Errors
///
/// Fails if the task is in another state.
pub(crate) fn ensure_retryable(task: &Task) -> Result<(), Error> {
    match task.state {
        TaskState::Failed | TaskState::Error | TaskState::Dropped => Ok(()),
        state => Err(Error::other(format!(
            "task {} is {state}; only a task that failed, ended in an error, or was dropped can be \
             retried",
            task.id
        ))),
    }
}
