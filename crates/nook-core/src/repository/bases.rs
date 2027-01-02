//! Which commit the changes of a task are compared with: the one that its branch started at, until
//! the branch merges its base branch. What others changed there must not count.
//!
//! Nothing that the agent says or leaves in the repository decides which part of a merge is from
//! the base branch, only the hashes that GitHub named, so a change of the agent is always counted.
//! The exception is the commits of earlier tasks that the task needs, which nook recorded itself.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::repository::git::{Git, PROTOCOLS, git, merge_tree};
use crate::repository::kept::Kept;
use crate::repository::task_git::TaskGit;
use crate::system::files::read_if_exists;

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
    static SEEN: Kept<String, Places> = Kept::new();
    let Some(places) = places_of(repo, commit)? else {
        return has_commit(repo, commit);
    };
    let key = commit.to_owned();
    if SEEN.get(repo, &key).as_ref() == Some(&places) {
        return Ok(true);
    }
    let is_there = has_commit(repo, commit)?;
    if is_there {
        SEEN.keep(repo, key, places);
    }
    Ok(is_there)
}

/// Each directory that can have the commit, and when it changed last.
type Places = Vec<(PathBuf, Option<(u64, i64, i64)>)>;

/// `None` if only Git knows them all.
fn places_of(repo: &Path, commit: &str) -> Result<Option<Places>, Error> {
    let Some(stores) = stores_of(repo.join("objects"))? else {
        return Ok(None);
    };
    let parts = ["pack", commit.get(..2).unwrap_or_default()];
    let places = { stores.iter() }.flat_map(|store| parts.map(|part| store.join(part)));
    let places = places.map(|place| {
        let changed = fs::metadata(&place).ok();
        let changed = changed.map(|it| (it.ino(), it.ctime(), it.ctime_nsec()));
        (place, changed)
    });
    Ok(Some(places.collect()))
}

/// The directory `objects`, and those that it borrows from, as after `git clone --shared`.
fn stores_of(objects: PathBuf) -> Result<Option<Vec<PathBuf>>, Error> {
    let mut stores = vec![objects];
    let mut next = 0;
    while let Some(store) = stores.get(next) {
        let store = store.clone();
        let borrows = read_if_exists(&store.join("info/alternates"))?.unwrap_or_default();
        for line in borrows.split(|byte| *byte == b'\n') {
            match line.first() {
                None | Some(b'#') => continue,
                // With quotes, as around a name with a line break.
                Some(b'"') => return Ok(None),
                Some(_) => {}
            }
            let borrowed = store.join(OsStr::from_bytes(line));
            if !stores.contains(&borrowed) {
                stores.push(borrowed);
            }
        }
        // Git follows them only so far, also if they go round in a circle.
        if stores.len() > MANY {
            return Ok(None);
        }
        next += 1;
    }
    Ok(Some(stores))
}

const MANY: usize = 20;

pub(crate) fn is_ancestor(repo: &Path, ancestor: &str, commit: &str) -> Result<bool, Error> {
    git(repo, ["merge-base", "--is-ancestor", ancestor, commit]).succeeds()
}

#[cfg(test)]
mod tests;
