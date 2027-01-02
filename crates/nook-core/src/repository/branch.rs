//! Only local refs are used and nothing is fetched.

use std::fs;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::repository::git::git;
use nook_protocol::task::TaskId;

pub use nook_protocol::branch::*;

pub use default::default_branch;
pub(crate) use default::{commit_at, default_branch_at};

mod default;

/// Refuses also names that git would expand, such as `@{-1}`, or take for an option.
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

/// Also the branches on `origin`, because a new branch with such a name could not be pushed.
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

pub(crate) fn resolve_branch(repo: &Path, branch: &str) -> Result<String, Error> {
    let not_found = || Error::BranchNotFound {
        branch: branch.to_owned(),
    };
    if branch.starts_with('-') {
        return Err(not_found());
    }
    let name = format!("refs/heads/{branch}");
    let spec = format!("{name}^{{commit}}");
    let commit = git(repo, ["rev-parse", "--verify", "--quiet", &spec]).line()?;
    if let Some(commit) = commit {
        return Ok(commit);
    }
    // Git says the same of a ref that it cannot read.
    Err(if exists(repo, &name)? {
        Error::other(format!(
            "the branch {branch:?} is there, but Git cannot read its commit"
        ))
    } else {
        not_found()
    })
}

/// `None` if there is certainly no such branch.
pub(crate) fn find_branch(repo: &Path, branch: &str) -> Result<Option<String>, Error> {
    match resolve_branch(repo, branch) {
        Err(Error::BranchNotFound { .. }) => Ok(None),
        resolved => resolved.map(Some),
    }
}

/// Also true for a ref that names no commit.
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
        if above.any(|name| look(name).is_ok_and(|exists| exists)) {
            return Ok(false);
        }
        // Git 2.43 fails for `a` if there is `a/b`, and for an empty name.
        let place = ["rev-parse", "--path-format=absolute", "--git-path", name];
        let is_dir = |place: PathBuf| fs::symlink_metadata(place).is_ok_and(|it| it.is_dir());
        if git(repo, place).path().is_ok_and(is_dir) {
            Ok(false)
        } else {
            Err(error)
        }
    })
}

/// `action` is what the failure refuses, such as `approved`.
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
