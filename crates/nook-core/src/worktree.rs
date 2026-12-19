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
//! [`create`] and [`clean()`] change the repository's metadata, so each holds the
//! [`ProjectLock`] of the project while it works: they run one at a time per
//! project and in parallel across projects. `prepare` and everything that
//! happens inside a worktree do not take it.

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::branch::resolve_branch;
use crate::git::{git_line, run, run_git};
use crate::lock::ProjectLock;
use crate::task::Task;

mod clean;
mod prepare;

pub(crate) use clean::has_worktree;
pub use clean::{Cleaned, KeptBecause, Outcome, clean};
pub use prepare::{Preparation, prepare};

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
/// [`Error::BranchNotFound`] if `base` is not a local branch,
/// [`Error::WorktreeExists`] if anything exists at the worktree path,
/// [`Error::BranchExists`] if the task's branch exists,
/// [`Error::NonUtf8Path`] if the worktree path is not UTF-8,
/// [`Error::CreateWorktreeDir`] if the parent directory cannot be created,
/// and [`Error::Git`] if git cannot be run or `git worktree add` fails.
pub fn create(lock: &Path, repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
    let _lock = ProjectLock::acquire(lock)?;
    let base_commit = resolve_branch(repo, base)?;
    // `symlink_metadata` so that a dangling symlink counts as taken.
    if std::fs::symlink_metadata(&task.worktree).is_ok() {
        return Err(Error::WorktreeExists {
            path: task.worktree.clone(),
        });
    }
    let branch_ref = format!("refs/heads/{}", task.branch);
    if git_line(repo, &["rev-parse", "--verify", "--quiet", &branch_ref])?.is_some() {
        return Err(Error::BranchExists {
            branch: task.branch.clone(),
        });
    }
    if let Some(parent) = task.worktree.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|source| Error::CreateWorktreeDir {
                path: parent.to_path_buf(),
                source,
            })?;
    }
    let worktree = task.worktree.to_str().ok_or_else(|| Error::NonUtf8Path {
        path: task.worktree.clone(),
    })?;
    // The commit hash, not the branch name, so the start point cannot move
    // or be ambiguous.
    let args = [
        "worktree",
        "add",
        "--quiet",
        "-b",
        &task.branch,
        worktree,
        &base_commit,
    ];
    let output = run(repo, &args)?;
    if !output.status.success() {
        return Err(Error::Git {
            command: args.join(" "),
            detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    tracing::debug!(branch = %task.branch, %base_commit, "created the worktree {}", task.worktree.display());
    Ok(base_commit)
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
