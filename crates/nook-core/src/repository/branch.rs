//! The branches of a repository: the names that tasks may use, the default
//! branch, and the base branch.
//!
//! Only local refs are used and nothing is fetched.

use std::path::Path;

use crate::Error;
use crate::repository::git::git;
use nook_protocol::task::TaskId;

pub use nook_protocol::branch::*;

pub use default::default_branch;
pub(crate) use default::default_branch_at;

mod default;

/// Checks that `name` is a branch name git accepts and that it stays what
/// it was written as.
///
/// Names such as `@{-1}`, which git would expand to another branch, are
/// refused, and so are names that start with `-`, which git would take for
/// an option.
///
/// # Errors
///
/// Fails if the name is not valid or git cannot be run.
pub fn parse(repo: &Path, name: &str) -> Result<BranchName, Error> {
    let invalid = || Error::other(format!("{name:?} is not a valid branch name"));
    if name.starts_with('-') {
        return Err(invalid());
    }
    let output = git(repo, ["check-ref-format", "--branch", name]).output()?;
    let expanded = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && expanded.trim() == name {
        Ok(BranchName::accepted(name))
    } else {
        Err(invalid())
    }
}

/// The names of the local branches, and of those on `origin` as far as the repository
/// knows them. A new branch with the name of one on `origin` could not be pushed.
pub(crate) fn known_names(repo: &Path) -> Result<Vec<String>, Error> {
    const LOCAL: &str = "refs/heads/";
    const ORIGIN: &str = "refs/remotes/origin/";
    let refs = git(repo, ["for-each-ref", "--format=%(refname)", LOCAL, ORIGIN]).text()?;
    let names = refs.lines().filter_map(|name| {
        name.strip_prefix(LOCAL)
            .or_else(|| name.strip_prefix(ORIGIN))
    });
    Ok(names.map(str::to_owned).collect())
}

/// Resolves the local branch `branch` to the full hash of its commit.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] only if it is certain that there is no such branch, and
/// another error if it cannot be read now.
pub(crate) fn resolve_branch(repo: &Path, branch: &str) -> Result<String, Error> {
    let not_found = || Error::BranchNotFound {
        branch: branch.to_owned(),
    };
    if branch.is_empty() || branch.starts_with('-') {
        return Err(not_found());
    }
    let name = format!("refs/heads/{branch}");
    let spec = format!("{name}^{{commit}}");
    let commit = git(repo, ["rev-parse", "--verify", "--quiet", &spec]).line()?;
    if let Some(commit) = commit {
        return Ok(commit);
    }
    // Git says the same of a ref that it cannot read. This tells them apart.
    Err(if exists(repo, &name)? {
        Error::other(format!(
            "the branch {branch:?} is there, but Git cannot read its commit"
        ))
    } else {
        not_found()
    })
}

/// Whether there is a ref `name`, also one that names no commit. Fails if it cannot be read.
fn exists(repo: &Path, name: &str) -> Result<bool, Error> {
    let look = |name: &str| {
        let mut look = git(repo, ["show-ref", "--exists", name]);
        let output = look.output()?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(2) => Ok(false),
            _ => Err(look.failure(&output)),
        }
    };
    look(name).or_else(|error| {
        // Git fails also for `main/x` if there is `main`, and then there can be none.
        let mut above = Path::new(name).ancestors().skip(1).filter_map(Path::to_str);
        let is_impossible = above.any(|name| look(name).is_ok_and(|exists| exists));
        if is_impossible { Ok(false) } else { Err(error) }
    })
}

/// Fails unless the local branch `branch` of task `id` still points to the
/// commit `checked`. `action` is what the failure refuses, such as `approved`.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if the branch is gone. Also fails if it points
/// elsewhere or git cannot be run.
pub(crate) fn ensure_at(
    repo: &Path,
    id: TaskId,
    branch: &str,
    checked: &str,
    action: &'static str,
) -> Result<(), Error> {
    let current = resolve_branch(repo, branch)?;
    if current == checked {
        return Ok(());
    }
    Err(Error::other(format!(
        "the branch {branch:?} of task {id} points to {current}, but the commit that was checked \
         is {checked}, so the task was not {action}"
    )))
}

#[cfg(test)]
mod tests;
