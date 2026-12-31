//! Work in a worktree that neither its files nor a branch have, so that it would go with the worktree
//! without a word.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::clean::not_removed;
use crate::Error;
use crate::repository::git::{Git, listed};
use crate::repository::prepared::made::{LeftOut, is_below};
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::sparse::staged::Expected;

/// Fails if a file is staged in the worktree of `git` and the commit of Nook would have nothing of
/// it, because the file is as in the last commit, gone, or ignored. What is `left_out` or below one
/// of `ours` may go. `expected` is as for [`TaskGit::read_to_replace`].
pub(super) fn check_nothing_only_staged(
    git: &TaskGit,
    expected: &Expected,
    left_out: &LeftOut,
    ours: &HashSet<PathBuf>,
) -> Result<(), Error> {
    // A staged deletion holds nothing.
    let staged = ["diff-index", "--cached", "--diff-filter=AMT"];
    let mut staged = changed(git.git_with_its_index(&staged))?;
    staged.retain(|path| !is_below(ours, Path::new(path)));
    if staged.is_empty() {
        return Ok(());
    }
    git.read_to_replace(expected)?;
    git.add_changes(left_out)?;
    let committed: HashSet<String> = changed(git.git(["diff-index", "--cached"]))?
        .into_iter()
        .collect();
    staged.retain(|path| !committed.contains(path));
    if staged.is_empty() {
        return Ok(());
    }
    let why = format!(
        "changes are only staged there, and nook commits the files as they are; commit them, or \
         unstage what you do not need with git restore --staged <file>:\n{}",
        listed(&staged)
    );
    Err(Error::refused(
        not_removed(git.worktree(), &why).to_string(),
    ))
}

/// The files that differ from the last commit, as `diff_index` finds them.
fn changed(diff_index: Git) -> Result<Vec<String>, Error> {
    diff_index
        .args(["--name-only", "--no-renames", "-z"])
        .args(["--ignore-submodules=dirty", "HEAD", "--"])
        .entries()
}

/// A commit that somebody made in the worktree of `git` without a branch and then left, and that no
/// ref leads to. Only the reflog of the worktree names it, which goes with the worktree. What an amend
/// or a rebase replaced is none.
pub(super) fn left_commit(git: &TaskGit) -> Result<Option<String>, Error> {
    let log = git.git(["reflog", "show", "--format=%gs", "HEAD"]).text()?;
    // The newest one is the first.
    let entries: Vec<&str> = log.lines().collect();
    let left = entries.windows(2).filter_map(|pair| {
        let (from, _) = pair[0]
            .strip_prefix("checkout: moving from ")?
            .split_once(' ')?;
        let is_commit = from.len() >= 40 && from.bytes().all(|it| it.is_ascii_hexdigit());
        let is_made = ["commit", "cherry-pick", "revert"].map(|by| pair[1].starts_with(by));
        (is_commit && is_made.contains(&true)).then_some(from)
    });
    let left: Vec<&str> = left.collect();
    if left.is_empty() {
        return Ok(None);
    }
    let nowhere = git.git(["rev-list", "--ignore-missing", "--max-count=1"]);
    let nowhere = nowhere.args(left).args(["--not", "--all"]);
    nowhere.reads_worktrees().line()
}

#[cfg(test)]
mod tests;
