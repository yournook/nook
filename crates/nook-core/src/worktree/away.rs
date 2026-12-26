//! Removing a worktree so that it is never there with only a part of its files.
//!
//! `git worktree remove` deletes one file after the other, and forgets the worktree only then. If
//! it is cut short, for example because the computer loses power, Git still knows the worktree,
//! and the files that are gone look as if the agent had deleted them: the next drop would commit
//! that. So the directory is moved away in one step first.

use std::path::Path;

use super::remove_listed;
use super::rest::{self, Keeper};
use super::submodules::without_modules;
use crate::Error;
use crate::error::describe;
use crate::task_dir;

/// Moves `worktree`, whose own Git directory is `git_dir`, to the directory of `keeper`, lets Git
/// forget it, and deletes it. Returns what could not be deleted, see [`rest::delete`]. If Git
/// fails, the worktree is moved back.
///
/// The caller holds the [`ProjectLock`](crate::lock::ProjectLock), and has made sure that nothing
/// [can be lost](super::teardown::check_removable).
///
/// # Errors
///
/// Fails if git fails.
pub(super) fn remove(
    repo: &Path,
    worktree: &Path,
    git_dir: &Path,
    keeper: Keeper<'_>,
) -> Result<Option<String>, Error> {
    let forget = |keeper| {
        let remove = || remove_listed(repo, &["--force"], worktree, keeper);
        without_modules(git_dir, remove)
    };
    let moved = match task_dir::take_in(keeper.nook, keeper.project, keeper.whose, worktree) {
        Ok(moved) => moved,
        Err(error) => {
            // Such as on a full disk, where removing it is what helps.
            tracing::warn!(error = describe(&error), "removing it where it is");
            return forget(Some(keeper));
        }
    };
    if let Err(error) = forget(None) {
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
    Ok(rest::delete_moved(&moved))
}
