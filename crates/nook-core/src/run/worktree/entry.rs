//! What the repository has of a worktree in its Git directory, also if `git worktree list` does not
//! say so: Git leaves out an entry that it cannot read, without a word.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::submodules::dirs_in;
use crate::Error;
use crate::system::files::{canonical, read_if_exists};

/// The directory of `worktree` can be gone. Fails if an entry cannot be read, because it could be
/// that of `worktree`.
pub(super) fn git_dir_of(common_dir: &Path, worktree: &Path) -> Result<Option<PathBuf>, Error> {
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

/// Whether `dir` has the files of the worktree at `worktree`, whose Git directory is `git_dir`:
/// its `.git` says so, also after `dir` was moved.
pub(super) fn names(dir: &Path, worktree: &Path, git_dir: &Path) -> Result<bool, Error> {
    let pointer = dir.join(".git");
    // A directory, or nothing, is no error: it says that this is something else.
    if !fs::metadata(&pointer).is_ok_and(|found| found.is_file()) {
        return Ok(false);
    }
    let written = read_if_exists(&pointer)?.unwrap_or_default();
    let named = written.trim_ascii_end().strip_prefix(b"gitdir: ");
    // It can be relative.
    let named = named.map(|named| canonical(&worktree.join(OsStr::from_bytes(named))));
    Ok(named == Some(canonical(git_dir)))
}

#[cfg(test)]
mod tests;
