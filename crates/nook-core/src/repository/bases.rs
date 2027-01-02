//! Which commit the changes of a task are compared with: the one that its branch started at, until
//! the branch merges its base branch. What others changed there must not count.
//!
//! Nothing that the agent says or leaves in the repository decides which part of a merge is from
//! the base branch, only the hashes that GitHub named, so a change of the agent is always counted.
//! The exception is the commits of earlier tasks that the task needs, which nook recorded itself.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::Error;
use crate::repository::git::{Git, PROTOCOLS, git, merge_tree};
use crate::repository::task_git::TaskGit;
use crate::system::paths::is_there;

/// The commits that GitHub named while the task had a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Bases(Vec<String>);

impl Bases {
    pub(crate) fn add(&mut self, named: Option<String>) {
        self.0
            .extend(named.filter(|commit| !self.0.contains(commit)));
    }

    pub(crate) fn named(&self) -> &[String] {
        &self.0
    }

    pub(crate) fn on_github(&self, repo: &Path) -> Result<Vec<String>, Error> {
        there(repo, &self.0)
    }

    /// `start` is where the task branch started. A merge that is not committed yet counts.
    pub(crate) fn merged(&self, git: &TaskGit, start: &str) -> Result<String, Error> {
        if self.0.is_empty() {
            return Ok(start.to_owned());
        }
        self.merged_in(git, start, &heads(git)?)
    }

    /// The same for what `heads` have.
    pub(crate) fn merged_in(
        &self,
        git: &TaskGit,
        start: &str,
        heads: &[&str],
    ) -> Result<String, Error> {
        let mut newest = start.to_owned();
        for named in &self.0 {
            if !git.git(["cat-file", "-e", named]).succeeds()? {
                continue;
            }
            let Some(common) = git.git(["merge-base", named]).args(heads).line()? else {
                continue;
            };
            if common == newest {
                continue;
            }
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

/// The parents that the next commit would have.
pub(crate) fn heads(git: &TaskGit) -> Result<Vec<&'static str>, Error> {
    let mut heads = vec!["HEAD"];
    let merging = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD^{commit}"];
    if git.git(merging).succeeds()? {
        heads.push("MERGE_HEAD");
    }
    Ok(heads)
}

/// Whether a merge of `other` into `commit` would change nothing, as after a squash or a rebase of
/// `other`.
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
    Ok(merged.status.success() && tree.is_some_and(|tree| tree == made.trim()))
}

/// Whether `commit` has commits of `base` that `start` lacks. GitHub merges what was changed since
/// the newest commit that `base` and `commit` have in common, so a comparison with `start` can hide
/// that the changes of others are taken back.
pub(crate) fn has_more_of(
    repo: &Path,
    base: &str,
    commit: &str,
    start: &str,
) -> Result<bool, Error> {
    let common = git(repo, ["merge-base", "--all", base, commit]).find()?;
    for common in String::from_utf8_lossy(&common.unwrap_or_default()).lines() {
        if !is_ancestor(repo, common, start)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn there(repo: &Path, commits: &[String]) -> Result<Vec<String>, Error> {
    let mut found = Vec::new();
    for commit in commits {
        if has_commit(repo, commit)? {
            found.push(commit.clone());
        }
    }
    Ok(found)
}

/// In a partial clone, Git would otherwise fetch the commit to look whether it is there.
pub(crate) fn has_commit(repo: &Path, commit: &str) -> Result<bool, Error> {
    let look = git(repo, ["cat-file", "-e", commit]);
    look.env(PROTOCOLS, "").succeeds()
}

/// As [`has_commit`], for who asks again and again. It takes no Git as long as nothing was deleted
/// from where the commit can be.
pub(crate) fn has_commit_still(repo: &Path, commit: &str) -> Result<bool, Error> {
    type Seen = BTreeMap<(PathBuf, String), Places>;
    const LAST: usize = 64;
    static SEEN: Mutex<Seen> = Mutex::new(BTreeMap::new());
    let seen = || SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(places) = places_of(repo, commit)? else {
        return has_commit(repo, commit);
    };
    let key = (repo.to_owned(), commit.to_owned());
    if seen().get(&key) == Some(&places) {
        return Ok(true);
    }
    let is_there = has_commit(repo, commit)?;
    if is_there {
        let mut seen = seen();
        if seen.len() == LAST {
            seen.clear();
        }
        seen.insert(key, places);
    }
    Ok(is_there)
}

/// When the two directories that can have the commit changed last.
type Places = [Option<(u64, i64, i64)>; 2];

/// `None` if the commit can also be in another repository.
fn places_of(repo: &Path, commit: &str) -> Result<Option<Places>, Error> {
    let objects = repo.join("objects");
    if is_there(&objects.join("info/alternates"))? {
        return Ok(None);
    }
    let changed = |dir: &str| {
        let dir = fs::metadata(objects.join(dir)).ok()?;
        Some((dir.ino(), dir.ctime(), dir.ctime_nsec()))
    };
    let of_commit = commit.get(..2).and_then(changed);
    Ok(Some([changed("pack"), of_commit]))
}

pub(crate) fn is_ancestor(repo: &Path, ancestor: &str, commit: &str) -> Result<bool, Error> {
    git(repo, ["merge-base", "--is-ancestor", ancestor, commit]).succeeds()
}
