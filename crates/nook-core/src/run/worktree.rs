//! Creating, preparing, and removing the branch and worktree of a task.
//!
//! The mapping of branches to directories is not injective (`feature/login` and `feature-login`
//! share a directory), and it is applied once, when the task is created. After that both are read
//! from the stored task and neither is derived from the other.
//!
//! [`create`], [`clean()`], dropping, and restoring change the repository's metadata, so each holds
//! the [`ProjectLock`] of the project while it works, also during the teardown. Only the files of a
//! new worktree are written [without the lock](making).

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
mod late;
pub(crate) mod making;
mod prepare;
pub(crate) mod reclaim;
pub(crate) mod rest;
mod submodules;
mod teardown;
mod tracked;
mod unsaved;
pub(crate) mod walk;

/// For what Git does while the [`ProjectLock`] is held: it only makes or removes the entry of a
/// worktree, which takes moments.
const LOCKED_LIMIT: Duration = Duration::from_mins(1);

/// Returns the full hash of the commit the branch starts at. Nothing is fetched, and an existing
/// branch or directory is never reused or replaced.
pub fn create(lock: &Path, repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
    let _lock = ProjectLock::acquire_to_create(lock)?;
    let base_commit = resolve_branch(repo, base)?;
    ensure_none(repo, task)?;
    register(repo, task, Some(&base_commit))?;
    making::fill(&task.worktree, &base_commit)?;
    Ok(base_commit)
}

/// The caller holds the [`ProjectLock`].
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

/// The entry has [no files](making::fill) yet. Without the commit `new`, the branch is there
/// already.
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
        // The hash is used, because the name of a branch could move or be ambiguous.
        git().args(["branch", &task.branch, commit]).run()?;
    }
    let add = ["worktree", "add", "--quiet", "--lock", "--no-checkout"];
    let add = git().args(add).args([worktree, &task.branch]);
    add.reads_worktrees().run()
}

/// The caller holds the [`ProjectLock`]. What Git cannot delete of a worktree that it has forgotten
/// is deleted here. Returns what is left even then, see [`rest::delete`].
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

/// This is a step of the task of `keeper`, so that it cannot hold the [`ProjectLock`] for ever.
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

/// The caller does not hold `lock`. It is taken if Git has to be asked: Git reads the entries of
/// all worktrees for the list, and nook may be making or removing one.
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
