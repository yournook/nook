//! What a retry of a task starts from: the runs that it already had.
//!
//! A retry runs the agent again in the worktree of the task, on top of what is
//! there: the commits of earlier runs, and the changes that an agent or a person
//! left. The worktree is prepared again only if no run has finished preparing it.
//! A task that was dropped has only its branch, so it gets a new worktree from that.
//! The first run of a task is read in the same way, and finds nothing.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::records::config::LoadedConfig;
use crate::records::task::history::{History, Readiness};
use crate::records::task::{Task, TaskState};
use crate::repository::branch::resolve_branch;
use crate::repository::prepared;
use crate::repository::task_git::TaskGit;
use crate::run::worktree::has_worktree;

pub use nook_protocol::retry::*;

pub(crate) mod opening;
pub(crate) mod output;

/// What a run starts from in the repository.
#[derive(Debug)]
pub(crate) enum Found {
    /// It is not recorded that a run has created a branch and a worktree.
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

/// The same as [`Found`], with the worktree opened.
#[derive(Debug)]
pub(crate) enum Opened {
    Nothing,
    Worktree {
        base_commit: String,
        /// It is known to be the one of the task in this repository.
        git: TaskGit,
    },
    Branch {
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
    /// `repo` is any path inside the repository, and `index` as for [`TaskGit::open`]. The caller
    /// holds the [`ProjectLock`](crate::system::lock::ProjectLock). A worktree that is not recorded
    /// is not found, see [`unrecorded`](crate::run::start::unrecorded).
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
    ) -> Result<Found, Error> {
        Ok(match self.open_worktree(repo, task, index)? {
            Opened::Nothing => Found::Nothing,
            Opened::Worktree { base_commit, .. } => Found::Worktree { base_commit },
            Opened::Branch { base_commit } => Found::Branch { base_commit },
        })
    }

    /// Like [`find_worktree`](Self::find_worktree), for a caller that goes on in the worktree. To
    /// open it again would trust the `.git` in it, which an agent can write.
    pub(crate) fn open_worktree(
        &self,
        repo: &Path,
        task: &Task,
        index: PathBuf,
    ) -> Result<Opened, Error> {
        let Some(base_commit) = self.base_commit.clone() else {
            return Ok(Opened::Nothing);
        };
        if self.readiness == Readiness::Removed && !has_worktree(repo, task)? {
            return match resolve_branch(repo, &task.branch) {
                Ok(_) => Ok(Opened::Branch { base_commit }),
                Err(Error::BranchNotFound { branch }) => Err(Error::other(format!(
                    "the branch {branch:?} of the dropped task {} is gone, so the task cannot run \
                     again",
                    task.id
                ))),
                Err(error) => Err(error),
            };
        }
        let git = TaskGit::reopen(task.id, repo, &task.worktree, index)?;
        git.ensure_on_branch(&task.branch)?;
        // Fails if the branch is gone.
        resolve_branch(repo, &task.branch)?;
        Ok(Opened::Worktree { base_commit, git })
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

#[cfg(test)]
mod tests;
