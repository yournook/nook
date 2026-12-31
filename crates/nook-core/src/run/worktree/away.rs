//! Removing a worktree so that it is never there with only a part of its files.
//!
//! `git worktree remove` deletes one file after the other, and forgets the worktree only then. If
//! it is cut short, for example because the computer loses power, Git still knows the worktree,
//! and the files that are gone look as if the agent had deleted them: the next drop would commit
//! that. So the directory is moved away in one step first.

use std::path::Path;

use super::remove_listed;
use super::rest::{self, Keeper};
use crate::Error;
use crate::system::error::describe;
use crate::system::task_dir::{self, gone};

/// Moves `worktree` to the directory of `keeper`, lets Git forget it, and leaves it to be
/// [deleted later](gone). If it has something that may stay then, it is deleted at once, and this
/// returns what could not be deleted, see [`rest::delete`]. If Git fails, the worktree is moved back.
/// `force` has the options with which Git removes it.
///
/// The caller holds the [`ProjectLock`](crate::system::lock::ProjectLock), and has made sure that
/// nothing [can be lost](super::teardown::check_removable).
///
/// # Errors
///
/// Fails if git fails.
pub(super) fn remove(
    repo: &Path,
    worktree: &Path,
    keeper: Keeper<'_>,
    force: &[&str],
) -> Result<Option<String>, Error> {
    let moved = match task_dir::take_in(keeper.nook, keeper.project, keeper.id, worktree) {
        Ok(moved) => moved,
        Err(error) => {
            // Such as on a full disk, where removing it is what helps.
            tracing::warn!(error = describe(&error), "removing it where it is");
            return remove_listed(repo, force, worktree, Some(keeper));
        }
    };
    if let Err(error) = remove_listed(repo, force, worktree, Some(keeper)) {
        return Err(match std::fs::rename(&moved, worktree) {
            Ok(()) => error,
            Err(source) => Error::failed(
                format!(
                    "{}; the files of the worktree are in {} now, and could not be moved back",
                    describe(&error),
                    moved.display()
                ),
                source,
            ),
        });
    }
    if gone::take(keeper.nook, keeper.project, keeper.id, &moved) {
        return Ok(None);
    }
    Ok(rest::delete_moved(&moved))
}
