//! Creating the branch and worktree of a task.
//!
//! A task works on its own branch in its own worktree. The branch maps to the
//! directory by replacing every `/` with `-`, so `nook/1` lives in
//! `<data dir>/worktrees/<project>/nook-1`. The mapping is not injective
//! (`feature/login` and `feature-login` share a directory), and it is applied
//! once, when the task is created. After that the branch and the directory are
//! both read from the stored task and neither is derived from the other.
//!
//! The branch starts at the local base branch, which works offline. For a task that needs
//! the changes of others, [`crate::start`] says where it starts, which may need GitHub. No
//! other branch ever moves.
//!
//! A new worktree then gets prepared, in this order: the files of
//! `worktree.copy` are copied from the original repository, the directories of
//! `worktree.shared` are symlinked to it, and `worktree.setup` runs in the
//! worktree. A failed step stops the preparation and moves the task to Error.
//! What was copied and linked is recorded as an event of the task, and so is what setup made
//! and Git does not ignore.
//!
//! [`clean()`] ends a task: it cancels one that has not started, and for a finished one it
//! removes the worktree and deletes the branch only if it is merged into the
//! base. The worktree is found through the stored task, never by name. The
//! recorded copies, links, and files of setup do not count as changes while they are as
//! recorded, so they go with the worktree.
//!
//! Dropping a task, which the user gives up, also cancels one that has not started and removes
//! the worktree, but never the branch. What was not committed is committed to it
//! first. The task can run again later: `restore` makes a new worktree from the
//! branch, which is prepared like the first one. If nothing happens in that run, the task
//! is dropped as before, and the new worktree is removed in the same way.
//!
//! A task whose pull request was merged is closed like a dropped one, but its branch is
//! deleted if it points to the commit that GitHub merged.
//!
//! All of these run `worktree.teardown` in the worktree right before they remove it, after
//! every check that could still refuse. If it fails or takes too long, the worktree is
//! removed all the same, and the reason of the task says so. Only if somebody made a commit in a
//! submodule meanwhile that would be lost, the worktree and the task stay, and the error says so.
//!
//! [`create`], [`clean()`], dropping, and restoring change the repository's
//! metadata, so each holds the [`ProjectLock`] of the project while it works, also during
//! the teardown: they run one at a time per project and in parallel across projects. `prepare` and
//! everything that happens inside a worktree do not take it.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::branch::resolve_branch;
use crate::git::{Git, Hooks, git};
use crate::lock::ProjectLock;
use crate::private;
use crate::task::Task;

mod around;
mod away;
mod by_rule;
mod clean;
mod commits;
mod drop_task;
mod entry;
pub(crate) mod event;
mod gone;
mod inventory;
mod prepare;
pub(crate) mod protocol;
pub(crate) mod reclaim;
pub(crate) mod rest;
mod submodules;
mod teardown;
mod tracked;

pub use around::worktree_around;
pub(crate) use by_rule::drop_by_rule;
pub use clean::{KeptBecause, Outcome, clean};
pub(crate) use clean::{
    branch_commit, canonical, delete_branch, has_worktree, is_locked, worktrees_on,
};
pub use drop_task::DropOutcome;
pub(crate) use drop_task::{
    HAS_WORKTREE, Place, close_merged, drop_again, drop_task, was_branch_deleted,
    why_drop_by_itself,
};
pub(crate) use gone::is_gone;
pub use prepare::{Preparation, prepare};
pub(crate) use prepare::{place_files, set_up_again};
pub use protocol::Ended;
use rest::Keeper;
pub use teardown::Teardown;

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
/// Fails if the project lock cannot be taken, if `base` is not a local branch, if
/// anything exists at the worktree path, if the task's branch exists, if the worktree
/// path is not UTF-8, if the parent directory cannot be created, and if git cannot be run
/// or `git worktree add` fails.
pub fn create(lock: &Path, repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
    let _lock = ProjectLock::acquire(lock)?;
    let base_commit = resolve_branch(repo, base)?;
    ensure_none(repo, task)?;
    create_at(repo, task, &base_commit)?;
    Ok(base_commit)
}

/// Fails if the branch of `task` exists, or anything at the path of its worktree. The caller
/// holds the [`ProjectLock`].
pub(crate) fn ensure_none(repo: &Path, task: &Task) -> Result<(), Error> {
    ensure_free(&task.worktree)?;
    let branch_ref = format!("refs/heads/{}", task.branch);
    if git(repo, ["rev-parse", "--verify", "--quiet", &branch_ref])
        .line()?
        .is_some()
    {
        return Err(Error::other(format!(
            "the branch {:?} already exists, so the task was not started",
            task.branch
        )));
    }
    Ok(())
}

/// Creates the branch and the worktree of `task`, starting at `commit`. The caller holds the
/// [`ProjectLock`] and knows that there are [none](ensure_none).
pub(crate) fn create_at(repo: &Path, task: &Task, commit: &str) -> Result<(), Error> {
    // The commit hash, not the branch name, so the start point cannot move
    // or be ambiguous.
    let new = ["-b", &task.branch];
    add(repo, &new, &task.worktree, commit)?;
    tracing::debug!(branch = %task.branch, commit, "created the worktree {}", task.worktree.display());
    Ok(())
}

/// Creates a worktree for the branch of `task`, whose earlier worktree was removed
/// when the task was dropped. The other parameters are as for [`create`], and the
/// [`ProjectLock`] is held in the same way.
///
/// # Errors
///
/// Fails as [`create`] does, except for the base and an existing branch. It also fails if
/// the branch is gone or checked out somewhere else.
pub(crate) fn restore(lock: &Path, repo: &Path, task: &Task) -> Result<(), Error> {
    let _lock = ProjectLock::acquire(lock)?;
    ensure_free(&task.worktree)?;
    add(repo, &[], &task.worktree, &task.branch)?;
    tracing::debug!(branch = %task.branch, "restored the worktree {}", task.worktree.display());
    Ok(())
}

/// Fails if anything is at `worktree`.
fn ensure_free(worktree: &Path) -> Result<(), Error> {
    // `symlink_metadata` so that a dangling symlink counts as taken.
    if std::fs::symlink_metadata(worktree).is_ok() {
        return Err(Error::other(format!(
            "{} already exists, so the task was not started",
            worktree.display()
        )));
    }
    Ok(())
}

/// Runs `git worktree add` with `options`, so that `worktree` has `start` checked out.
fn add(repo: &Path, options: &[&str], worktree: &Path, start: &str) -> Result<(), Error> {
    if let Some(parent) = worktree.parent() {
        private::create_dir(parent).map_err(|source| {
            Error::failed(format!("could not create {}", parent.display()), source)
        })?;
    }
    let worktree = worktree
        .to_str()
        .ok_or_else(|| Error::non_utf8_path(worktree))?;
    Git::new(Hooks::On, None, repo)
        .args(["worktree", "add", "--quiet"])
        .args(options)
        .args([worktree, start])
        .run()
}

/// Creates `worktree` for a [trial](crate::trial), with `commit` checked out on no branch, so
/// that the repository gets none. The [`ProjectLock`] is held as for [`create`].
///
/// # Errors
///
/// Fails as [`create`] does, except for the base and the branch.
pub(crate) fn create_detached(
    lock: &Path,
    repo: &Path,
    worktree: &Path,
    commit: &str,
) -> Result<(), Error> {
    let _lock = ProjectLock::acquire(lock)?;
    add(repo, &["--detach"], worktree, commit)
}

/// Makes the repository forget the `worktree` that [`create_detached`] made, however far it
/// got, and deletes it with all that is in it. Does nothing if Git does not know it. Returns what
/// could not be deleted, see [`rest::delete`].
///
/// # Errors
///
/// Fails if the project lock cannot be taken, if the path is not UTF-8, and if git cannot be
/// run or fails.
pub(crate) fn remove_detached(
    repo: &Path,
    worktree: &Path,
    keeper: Keeper<'_>,
) -> Result<Option<String>, Error> {
    let _lock = ProjectLock::acquire(&keeper.nook.project_lock(keeper.project))?;
    if !clean::is_listed(repo, worktree)? {
        return Ok(None);
    }
    // Git locks a worktree while it creates it, and only the second `--force` is for that.
    remove_listed(repo, &["--force", "--force"], worktree, Some(keeper))
}

/// Runs `git worktree remove` for `worktree` with `options`. The caller holds the
/// [`ProjectLock`]. What Git cannot delete of a worktree that it has forgotten is deleted here.
/// Returns what is left even then, see [`rest::delete`].
fn remove_listed(
    repo: &Path,
    options: &[&str],
    worktree: &Path,
    keeper: Option<Keeper<'_>>,
) -> Result<Option<String>, Error> {
    let name = worktree
        .to_str()
        .ok_or_else(|| Error::non_utf8_path(worktree))?;
    let was_listed = clean::is_listed(repo, worktree)?;
    let removed = git(repo, ["worktree", "remove"]).args(options).args([name]);
    let Err(error) = removed.run() else {
        return Ok(None);
    };
    // Git refused to remove it, or it is none of the repository.
    if !was_listed || clean::is_listed(repo, worktree)? {
        return Err(error);
    }
    Ok(rest::delete(worktree, keeper))
}

/// The working tree that the repository with the Git directory `git_dir` was
/// created with, which git lists first.
pub(crate) fn main_worktree(git_dir: &Path) -> Result<PathBuf, Error> {
    let list = git(git_dir, ["worktree", "list", "--porcelain", "-z"]).text()?;
    list.split('\0')
        .next()
        .and_then(|field| field.strip_prefix("worktree "))
        .map(PathBuf::from)
        .ok_or_else(|| Error::git("worktree list", "unexpected output"))
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::*;

    #[test]
    fn what_git_does_not_remove_on_purpose_stays() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x").commit("a commit");
        let locked = home.path().join("locked");
        repo.git(&["worktree", "add", "-q", locked.to_str().unwrap()]);
        repo.git(&["worktree", "lock", locked.to_str().unwrap()]);
        let unknown = home.path().join("unknown");
        std::fs::create_dir(&unknown).unwrap();
        std::fs::write(unknown.join("file"), "x").unwrap();

        for worktree in [locked, unknown] {
            remove_listed(repo.path(), &["--force"], &worktree, None).unwrap_err();
            assert!(worktree.join("file").exists(), "{}", worktree.display());
        }
    }
}
