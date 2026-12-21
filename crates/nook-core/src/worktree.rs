//! Creating the branch and worktree of a task.
//!
//! A task works on its own branch in its own worktree. The branch maps to the
//! directory by replacing every `/` with `-`, so `nook/1` lives in
//! `<data dir>/worktrees/<project>/nook-1`. The mapping is not injective
//! (`feature/login` and `feature-login` share a directory), and it is applied
//! once, when the task is created. After that the branch and the directory are
//! both read from the stored task and neither is derived from the other.
//!
//! Only local refs are used and nothing is fetched, so creating a worktree
//! works offline and never moves a branch.
//!
//! A new worktree then gets prepared, in this order: the files of
//! `worktree.copy` are copied from the original repository, the directories of
//! `worktree.shared` are symlinked to it, and `worktree.setup` runs in the
//! worktree. A failed step stops the preparation and moves the task to Error.
//! What was copied and linked is recorded as an event of the task.
//!
//! [`clean()`] ends a task: it cancels a queued one, and for a finished one it
//! removes the worktree and deletes the branch only if it is merged into the
//! base. The worktree is found through the stored task, never by name. The
//! recorded copies and links do not count as changes while they are as
//! prepared, so they go with the worktree.
//!
//! Dropping a task, which the user gives up, also cancels a queued one and removes
//! the worktree, but never the branch. What was not committed is committed to it
//! first. The task can run again later: `restore` makes a new worktree from the
//! branch, which is prepared like the first one.
//!
//! A task whose pull request was merged is closed like a dropped one, but its branch is
//! deleted if it points to the commit that GitHub merged.
//!
//! [`create`], [`clean()`], dropping, and restoring change the repository's
//! metadata, so each holds the [`ProjectLock`] of the project while it works: they
//! run one at a time per project and in parallel across projects. `prepare` and
//! everything that happens inside a worktree do not take it.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::Error;
#[cfg(doc)]
use crate::branch::BranchError;
use crate::branch::resolve_branch;
use crate::git::{git_line, output_of, run_git, set_up_with_hooks};
use crate::lock::ProjectLock;
use crate::task::Task;

mod clean;
mod drop_task;
mod error;
pub(crate) mod event;
mod prepare;
pub(crate) mod protocol;

pub(crate) use clean::has_worktree;
pub use clean::{Cleaned, KeptBecause, Outcome, clean};
pub use drop_task::{DropOutcome, Dropped};
pub(crate) use drop_task::{Place, close_merged, drop_task, was_branch_deleted};
pub use error::WorktreeError;
pub use prepare::{Preparation, PrepareError, prepare};

/// Creates the branch and the worktree of `task`, starting at the local
/// branch `base`, and returns the full hash of the commit the branch starts at.
///
/// The branch and the directory are taken from the stored task. Nothing is
/// fetched, and an existing branch or directory is never reused or replaced.
/// `repo` is any path inside the repository, and `lock` the lock file of the
/// project, from [`NookDir::project_lock`](crate::paths::NookDir::project_lock).
/// The whole function holds the [`ProjectLock`], so it waits for another
/// operation that changes the repository's metadata.
///
/// # Errors
///
/// Returns [`Error::ProjectLock`] if the project lock cannot be taken,
/// [`BranchError::BranchNotFound`] if `base` is not a local branch,
/// [`WorktreeError::WorktreeExists`] if anything exists at the worktree path,
/// [`WorktreeError::BranchExists`] if the task's branch exists,
/// [`Error::NonUtf8Path`] if the worktree path is not UTF-8,
/// [`WorktreeError::CreateWorktreeDir`] if the parent directory cannot be created,
/// and [`Error::Git`] if git cannot be run or `git worktree add` fails.
pub fn create(lock: &Path, repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
    let _lock = ProjectLock::acquire(lock)?;
    let base_commit = resolve_branch(repo, base)?;
    ensure_free(&task.worktree)?;
    let branch_ref = format!("refs/heads/{}", task.branch);
    if git_line(repo, &["rev-parse", "--verify", "--quiet", &branch_ref])?.is_some() {
        return Err(WorktreeError::BranchExists {
            branch: task.branch.clone(),
        }
        .into());
    }
    // The commit hash, not the branch name, so the start point cannot move
    // or be ambiguous.
    add(repo, &task.worktree, |worktree| {
        vec!["-b", &task.branch, worktree, &base_commit]
    })?;
    tracing::debug!(branch = %task.branch, %base_commit, "created the worktree {}", task.worktree.display());
    Ok(base_commit)
}

/// Creates a worktree for the branch of `task`, whose earlier worktree was removed
/// when the task was dropped. The other parameters are as for [`create`], and the
/// [`ProjectLock`] is held in the same way.
///
/// # Errors
///
/// Returns the errors of [`create`] except for those about the base and about an
/// existing branch. [`Error::Git`] is also the one if the branch is gone or checked
/// out somewhere else.
pub(crate) fn restore(lock: &Path, repo: &Path, task: &Task) -> Result<(), Error> {
    let _lock = ProjectLock::acquire(lock)?;
    ensure_free(&task.worktree)?;
    add(repo, &task.worktree, |worktree| {
        vec![worktree, &task.branch]
    })?;
    tracing::debug!(branch = %task.branch, "restored the worktree {}", task.worktree.display());
    Ok(())
}

/// Fails if anything is at `worktree`.
fn ensure_free(worktree: &Path) -> Result<(), Error> {
    // `symlink_metadata` so that a dangling symlink counts as taken.
    if std::fs::symlink_metadata(worktree).is_ok() {
        return Err(WorktreeError::WorktreeExists {
            path: worktree.to_path_buf(),
        }
        .into());
    }
    Ok(())
}

/// Runs `git worktree add` with what `args` makes of the path of the worktree.
fn add<'a>(
    repo: &Path,
    worktree: &'a Path,
    args: impl FnOnce(&'a str) -> Vec<&'a str>,
) -> Result<(), Error> {
    if let Some(parent) = worktree.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|source| WorktreeError::CreateWorktreeDir {
                path: parent.to_path_buf(),
                source,
            })?;
    }
    let worktree = worktree.to_str().ok_or_else(|| Error::NonUtf8Path {
        path: worktree.to_path_buf(),
    })?;
    let mut all = vec!["worktree", "add", "--quiet"];
    all.extend(args(worktree));
    let mut git = Command::new("git");
    set_up_with_hooks(&mut git, repo);
    git.args(&all);
    output_of(&all, git).map(drop)
}

/// The working tree that the repository with the Git directory `git_dir` was
/// created with, which git lists first.
pub(crate) fn main_worktree(git_dir: &Path) -> Result<PathBuf, Error> {
    let list = run_git(git_dir, &["worktree", "list", "--porcelain", "-z"])?;
    list.split('\0')
        .next()
        .and_then(|field| field.strip_prefix("worktree "))
        .map(PathBuf::from)
        .ok_or_else(|| Error::Git {
            command: "worktree list".to_owned(),
            detail: "unexpected output".to_owned(),
        })
}
