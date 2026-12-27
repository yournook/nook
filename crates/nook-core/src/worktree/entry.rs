//! What the repository has of a worktree in its Git directory, also if `git worktree list` does not
//! say so: Git leaves out an entry that it cannot read, without a word.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::clean::canonical;
use super::submodules::dirs_in;
use crate::Error;
use crate::task_git::{dir_of, read_if_exists};

/// The Git directory of `worktree`, whose directory can be gone. `None` if the repository has none
/// for certain.
///
/// # Errors
///
/// Fails if git fails, or if an entry cannot be read, because it could be that of `worktree`.
pub(super) fn git_dir_of(repo: &Path, worktree: &Path) -> Result<Option<PathBuf>, Error> {
    let common_dir = dir_of(repo, "--git-common-dir")?;
    let pointer = canonical(worktree).join(".git");
    for git_dir in dirs_in(&common_dir.join("worktrees"))? {
        // Git does not know a worktree without this file either.
        let Some(written) = read_if_exists(&git_dir.join("gitdir"))? else {
            continue;
        };
        let written = git_dir.join(OsStr::from_bytes(written.trim_ascii_end()));
        if canonical(&written) == pointer {
            return Ok(Some(git_dir));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
