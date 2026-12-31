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
//! the changes of others, [`crate::run::start`] says where it starts, which may need GitHub. No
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
//! the teardown: they run one at a time per project and in parallel across projects. Only the refs
//! can be compared while a worktree is created, and its files are written [without the lock](making).
//! `prepare` and
//! everything that happens inside a worktree do not take it.

use std::ffi::OsStr;
use std::future::pending;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::Task;
use crate::repository::branch::resolve_branch;
use crate::repository::git::{Git, Hooks, git};
use crate::repository::project::dot_git_parent;
use crate::run::git_step::Worked;
use crate::system::files::is_gone;
use crate::system::lock::ProjectLock;
use crate::system::private;

pub use nook_protocol::worktree::*;

pub use clean::clean;
pub(crate) use clean::{
    branch_commit, delete_branch, has_index, has_worktree, is_locked, is_on_another_branch,
    worktrees_on,
};
pub(crate) use commits::unfinished;
pub(crate) use drop_task::{
    Place, close_merged, drop_again, drop_task, may_close_merged, was_branch_deleted,
};
use making::Making;
use nook_protocol::limit;
pub(crate) use prepare::set_up_again;
pub use prepare::{Preparation, prepare};
use rest::Keeper;
pub use teardown::Teardown;

mod away;
pub mod clean;
mod commits;
pub mod drop_task;
mod entry;
pub mod event;
pub(crate) mod making;
mod prepare;
pub(crate) mod reclaim;
pub(crate) mod rest;
mod submodules;
mod teardown;
mod tracked;
mod unsaved;
pub(crate) mod walk;

/// How long Git may work while the [`ProjectLock`] is held for it. It only has to make or remove the
/// entry of a worktree, which takes moments.
const LOCKED_LIMIT: Duration = Duration::from_mins(1);

/// Creates the branch and the worktree of `task`, starting at the local
/// branch `base`, and returns the full hash of the commit the branch starts at.
///
/// The branch and the directory are taken from the stored task. Nothing is
/// fetched, and an existing branch or directory is never reused or replaced.
/// `repo` is any path inside the repository, and `lock` the lock file of the
/// project, from [`NookDir::project_lock`](crate::system::paths::NookDir::project_lock).
/// The whole function holds the [`ProjectLock`], so it waits for another
/// operation that changes the repository's metadata.
///
/// # Errors
///
/// Fails if the project lock cannot be taken, if `base` is not a local branch, if
/// anything exists at the worktree path, if the task's branch exists, if the worktree
/// path is not UTF-8, if the parent directory cannot be created, and if git cannot be run
/// or fails.
pub fn create(lock: &Path, repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
    let _lock = ProjectLock::acquire_to_create(lock)?;
    let base_commit = resolve_branch(repo, base)?;
    ensure_none(repo, task)?;
    register(repo, task, Some(&base_commit))?;
    making::fill(&task.worktree, &base_commit)?;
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

/// Creates a worktree for the branch of `task`, whose earlier worktree was removed
/// when the task was dropped.
///
/// # Errors
///
/// Fails as [`Making::make`] does, if the project lock cannot be taken, if anything exists at the
/// worktree path, and if the branch is gone or checked out somewhere else.
pub(crate) fn restore(store: &mut EventStore, making: &Making<'_>) -> Result<(), Error> {
    let Making {
        lock, repo, task, ..
    } = *making;
    let locks = ProjectLock::acquire_to_create(lock)?;
    ensure_free(&task.worktree)?;
    let commit = resolve_branch(repo, &task.branch)?;
    making.make(store, locks, &commit, false)?;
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

/// Makes the entry of the worktree of `task`, which is locked and has [no files](making::fill) yet. Its
/// branch is `new` and starts at that commit, or is there already.
fn register(repo: &Path, task: &Task, new: Option<&str>) -> Result<(), Error> {
    let worktree = &task.worktree;
    if let Some(parent) = worktree.parent() {
        private::create_dir(parent).map_err(|source| {
            Error::failed(format!("could not create {}", parent.display()), source)
        })?;
    }
    let worktree = worktree
        .to_str()
        .ok_or_else(|| Error::non_utf8_path(worktree))?;
    let git = || Git::new(Hooks::On, None, repo);
    // Not with `git worktree add -b`: that does the same, and could not be tried again then.
    if let Some(commit) = new {
        // The commit hash, not the name of a branch, so the start point cannot move or be ambiguous.
        git().args(["branch", &task.branch, commit]).run()?;
    }
    let add = ["worktree", "add", "--quiet", "--lock", "--no-checkout"];
    let add = git().args(add).args([worktree, &task.branch]);
    add.reads_worktrees().run()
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
    let removal = git(repo, ["worktree", "remove"]).args(options).args([name]);
    let removal = removal.reads_worktrees();
    let removed = match keeper {
        Some(keeper) => remove_within(worktree, keeper, || removal.run()),
        None => removal.run(),
    };
    let Err(error) = removed else {
        return Ok(None);
    };
    // Git refused to remove it, or it is none of the repository.
    if !was_listed || clean::is_listed(repo, worktree)? {
        return Err(error);
    }
    Ok(rest::delete(worktree, keeper))
}

/// Does `remove`, which runs Git to remove `worktree`, as a step of the task of `keeper`, so that it
/// cannot hold the [`ProjectLock`] for ever.
fn remove_within(
    worktree: &Path,
    keeper: Keeper<'_>,
    remove: impl FnOnce() -> Result<(), Error> + Send + 'static,
) -> Result<(), Error> {
    // Usually the files were moved away before.
    let limit = match is_gone(worktree) {
        Ok(true) => LOCKED_LIMIT,
        _ => making::FILES_LIMIT,
    };
    let mut store = EventStore::open(keeper.nook, keeper.project)?;
    match keeper.run_git(&mut store, limit, pending(), remove)? {
        Worked::Done(removed) => removed,
        Worked::TimedOut => Err(Error::other(format!(
            "Git did not remove the worktree {} in {}, so nook stopped it",
            worktree.display(),
            limit::show(limit)
        ))),
        Worked::GoesOn(error) => {
            let why = "could not stop Git, which removes the worktree";
            Err(Error::failed(why, error))
        }
    }
}

/// The working tree that the repository with the Git directory `git_dir` was
/// created with, which git lists first.
///
/// Usually its place says that, as it does to Git. Otherwise Git is asked, and `lock`, the lock file of
/// the project, which the caller does not hold, is taken for that: Git reads the entries of all
/// worktrees for the list, and nook may be making or removing one.
///
/// # Errors
///
/// Fails if the project lock cannot be taken, and if git cannot be run or fails.
pub(crate) fn main_worktree(lock: &Path, git_dir: &Path) -> Result<PathBuf, Error> {
    if let Some(folder) = dot_git_parent(git_dir) {
        return Ok(folder.to_path_buf());
    }
    let _lock = ProjectLock::acquire(lock)?;
    let list = clean::list_worktrees(git_dir)?;
    list.split(|&byte| byte == 0)
        .next()
        .and_then(|field| field.strip_prefix(b"worktree "))
        .map(|path| OsStr::from_bytes(path).into())
        .ok_or_else(|| Error::git("worktree list", "unexpected output"))
}

#[cfg(test)]
mod tests;
