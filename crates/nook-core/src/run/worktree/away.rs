//! Removing a worktree so that it is never there with only a part of its files.
//!
//! `git worktree remove` forgets the worktree only after it has deleted the files. If it is cut
//! short, for example because the computer loses power, the files that are gone look as if the
//! agent had deleted them: the next drop would commit that. So the directory is moved away in one
//! step first.
//!
//! A program can make the directory again before Git has forgotten the worktree, such as a watcher
//! or a container with a mount. Git refuses to remove the worktree then, and its files cannot come
//! back. So nook [makes Git forget it](forget_if_replaced), and leaves the new directory alone,
//! because only its owner knows what it is.

use std::fs;
use std::path::Path;

use super::clean::{not_known, not_removed};
use super::entry::{git_dir_of, names};
use super::remove_listed;
use super::rest::{self, Keeper};
use super::teardown::IS_LOCKED;
use crate::Error;
use crate::repository::task_git::dir_of;
use crate::system::error::describe;
use crate::system::files::{remove as remove_file, remove_dir};
use crate::system::paths::is_there;
use crate::system::task_dir::{self, gone};

/// Returns what could not be deleted, see [`rest::delete`]. `force` has the options with which Git
/// removes the worktree.
///
/// The caller holds the [`ProjectLock`](crate::system::lock::ProjectLock), and has made sure that
/// nothing [can be lost](super::teardown::check_removable).
pub(super) fn remove(
    repo: &Path,
    worktree: &Path,
    keeper: Keeper<'_>,
    force: &[&str],
) -> Result<Option<String>, Error> {
    match task_dir::take_in(keeper.nook, keeper.project, keeper.id, worktree) {
        Ok(moved) => forget(repo, worktree, keeper, force, &moved),
        Err(error) => {
            // Such as on a full disk, where removing it is what helps.
            tracing::warn!(error = describe(&error), "removing it where it is");
            remove_listed(repo, force, worktree, Some(keeper))
        }
    }
}

/// The files of the `worktree` are in `moved` now. Nobody looks at what a program still writes
/// there, so this does nothing else before Git has forgotten the worktree.
fn forget(
    repo: &Path,
    worktree: &Path,
    keeper: Keeper<'_>,
    force: &[&str],
    moved: &Path,
) -> Result<Option<String>, Error> {
    let forgotten = remove_listed(repo, force, worktree, Some(keeper)).or_else(|error| {
        if forget_if_replaced(repo, worktree, keeper)? {
            Ok(Some(not_known(worktree)))
        } else {
            Err(error)
        }
    });
    let replaced = forgotten.map_err(|error| match fs::rename(moved, worktree) {
        Ok(()) => error,
        Err(source) => Error::failed(
            format!(
                "{}; the files of the worktree are in {} now, and could not be moved back",
                describe(&error),
                moved.display()
            ),
            source,
        ),
    })?;
    if gone::take(keeper.nook, keeper.project, keeper.id, moved) {
        return Ok(replaced);
    }
    let left = replaced.into_iter().chain(rest::delete_moved(moved));
    Ok(left.reduce(|replaced, left| format!("{replaced}; {left}")))
}

/// Makes Git forget the `worktree` if nook has moved it away and something else is in its place,
/// which stays as it is. Returns whether it did.
///
/// This is also for the next try, because nook can have been killed right after the move. The
/// caller holds the [`ProjectLock`](crate::system::lock::ProjectLock).
pub(super) fn forget_if_replaced(
    repo: &Path,
    worktree: &Path,
    keeper: Keeper<'_>,
) -> Result<bool, Error> {
    if fs::symlink_metadata(worktree).is_err() {
        return Ok(false);
    }
    let Some(git_dir) = git_dir_of(&dir_of(repo, "--git-common-dir")?, worktree)? else {
        return Ok(false);
    };
    if names(worktree, worktree, &git_dir)? {
        return Ok(false);
    }
    let mut was_moved = false;
    for moved in task_dir::taken_in(keeper.nook, keeper.project, keeper.id) {
        was_moved |= names(&moved, worktree, &git_dir)?;
    }
    if !was_moved {
        return Ok(false);
    }
    if is_there(&git_dir.join("locked"))? {
        return Err(not_removed(worktree, IS_LOCKED));
    }
    // First, because Git knows no worktree without this file, whatever becomes of the rest.
    remove_file(&git_dir.join("gitdir"))?;
    remove_dir(&git_dir)?;
    tracing::warn!(
        "something made {} again after it was moved away, so Git was made to forget the worktree",
        worktree.display()
    );
    Ok(true)
}

#[cfg(test)]
mod tests;
