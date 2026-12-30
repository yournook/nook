//! Which commit the changes of a task are compared with.
//!
//! That is the commit that the task branch started at, until the task branch merges its
//! base branch, for example to solve a conflict of the pull request. What others changed
//! there would then count as changes of the task.
//!
//! Nothing that the agent says or leaves in the repository decides which part of a merge
//! is from the base branch: no message, no ref, and no parent of the merge. Nook takes the
//! hashes of the base branch that GitHub told it, which are in the events, and looks for
//! the newest commit that one of them and the task have in common. Such a commit is on the
//! base branch on GitHub, whatever the agent did, so a change of the agent is always
//! counted. If the agent merges something that GitHub has not named, that counts as a
//! change of the task too.
//!
//! The commits of the earlier tasks that the task needs are the exception. Nook recorded them
//! itself, and [`crate::run::earlier`] finds those that the task has got since it started.
//!
//! A task can also start at the commit of an earlier task, see [`crate::run::start`]. If that one
//! was merged with a squash, its commit is not on the base branch. What counts then is
//! whether the base branch has its changes.

use std::path::Path;

use crate::Error;
use crate::repository::git::{Git, git, merge_tree};
use crate::repository::task_git::TaskGit;

/// The commits of the base branch that GitHub named while the task had a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bases(Vec<String>);

impl Bases {
    /// Adds the commit that GitHub named now, if it named one.
    pub(crate) fn add(&mut self, named: Option<String>) {
        self.0
            .extend(named.filter(|commit| !self.0.contains(commit)));
    }

    /// Every one that GitHub named.
    pub(crate) fn named(&self) -> &[String] {
        &self.0
    }

    /// Those that the repository `repo` has.
    pub(crate) fn on_github(&self, repo: &Path) -> Result<Vec<String>, Error> {
        there(repo, &self.0)
    }

    /// The commit to compare the worktree of `git` with: the newest one of the base
    /// branch that it has merged, or else `start`, at which the task branch started. A
    /// merge that is not committed yet counts.
    pub(crate) fn merged(&self, git: &TaskGit, start: &str) -> Result<String, Error> {
        // As for every task without a pull request.
        if self.0.is_empty() {
            return Ok(start.to_owned());
        }
        let heads = heads(git)?;
        let mut newest = start.to_owned();
        for named in &self.0 {
            if !git.git(["cat-file", "-e", named]).succeeds()? {
                continue;
            }
            // The last commit that `named` and a merge of the heads have in common.
            let Some(common) = git.git(["merge-base", named]).args(&heads).line()? else {
                continue;
            };
            let is_newer = ["merge-base", "--is-ancestor", &newest, &common];
            if git.git(is_newer).succeeds()?
                || has_changes_of(|| git.git([""; 0]), &common, &newest)?
            {
                newest = common;
            }
        }
        Ok(newest)
    }
}

/// What the next commit in the worktree of `git` has as parents.
pub(crate) fn heads(git: &TaskGit) -> Result<Vec<&'static str>, Error> {
    let mut heads = vec!["HEAD"];
    let merging = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD^{commit}"];
    if git.git(merging).succeeds()? {
        heads.push("MERGE_HEAD");
    }
    Ok(heads)
}

/// Whether a merge of `other` into `commit`, which is on the base branch, would change nothing. That
/// is so if `other` was merged with a squash or a rebase: a task that started at a commit of an
/// earlier task then finds the changes in the base branch, but not the commit. `git` gives Git in
/// the repository.
pub(crate) fn has_changes_of(
    git: impl Fn() -> Git,
    commit: &str,
    other: &str,
) -> Result<bool, Error> {
    let git = || git().attributes_from(commit);
    let tree = format!("{commit}^{{tree}}");
    let tree = git().args(["rev-parse", "--verify", &tree]).line()?;
    let merged = merge_tree(git, &["--no-messages"], [commit, other])?;
    let made = String::from_utf8_lossy(&merged.stdout);
    // It does not succeed if there is a conflict.
    Ok(merged.status.success() && tree.is_some_and(|tree| tree == made.trim()))
}

/// Those of `commits` that the repository `repo` has.
pub(crate) fn there(repo: &Path, commits: &[String]) -> Result<Vec<String>, Error> {
    let mut found = Vec::new();
    for commit in commits {
        if has_commit(repo, commit)? {
            found.push(commit.clone());
        }
    }
    Ok(found)
}

/// Whether the repository `repo` has `commit`.
pub(crate) fn has_commit(repo: &Path, commit: &str) -> Result<bool, Error> {
    git(repo, ["cat-file", "-e", commit]).succeeds()
}

/// Whether `commit` has `ancestor` in its history. The repository `repo` has both.
pub(crate) fn is_ancestor(repo: &Path, ancestor: &str, commit: &str) -> Result<bool, Error> {
    git(repo, ["merge-base", "--is-ancestor", ancestor, commit]).succeeds()
}
