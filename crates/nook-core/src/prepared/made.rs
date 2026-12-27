//! What `worktree.setup` made in a worktree and Git does not ignore, which is not the work of
//! the agent.
//!
//! [`find`] records it once, when the setup has ended. A file or a link is no part of the
//! change of the task while it is as recorded, and [`LeftOut`] compares it each time that
//! matters. One that was changed since is the work of whoever changed it.
//!
//! Reading every file of a `node_modules` before each gate would be slow. Of a directory that
//! does not fit into the [`Budget`], only the path is recorded, and nothing in it is a part
//! of the change.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{file_hash, paths, still_the_same};
use crate::Error;
use crate::config;
use crate::event::{CopiedFile, MadeBySetup, MadeEntry, SharedLink, WorktreePrepared};
use crate::git::git;

/// How much [`find`] records.
#[derive(Debug, Clone, Copy)]
struct Budget {
    /// The files and links in directories of which every file is recorded.
    files: usize,
    /// Their size.
    bytes: u64,
    /// The entries. What comes after them is a part of the change, because Git gets each path
    /// as an argument.
    entries: usize,
}

const BUDGET: Budget = Budget {
    files: 500,
    bytes: 16 * 1024 * 1024,
    entries: 1000,
};

impl Budget {
    /// Takes `files` with `bytes` in all, or nothing if they do not fit.
    fn take(&mut self, files: usize, bytes: u64) -> bool {
        let left = self
            .files
            .checked_sub(files)
            .zip(self.bytes.checked_sub(bytes));
        if let Some((files, bytes)) = left {
            (self.files, self.bytes) = (files, bytes);
        }
        left.is_some()
    }
}

/// What is untracked in `worktree` and not ignored, except the paths of `others`, which the
/// setup did not make.
pub(crate) fn find(worktree: &Path, others: &HashSet<PathBuf>) -> Result<MadeBySetup, Error> {
    find_within(BUDGET, worktree, others)
}

fn find_within(
    mut budget: Budget,
    worktree: &Path,
    others: &HashSet<PathBuf>,
) -> Result<MadeBySetup, Error> {
    let files = untracked(worktree)?;
    // A directory in which nothing is tracked is one entry here, with `/` at the end.
    let tops = list(worktree, &["--directory", "--no-empty-directory"])?;
    let known: HashSet<&Path> = tops.iter().map(Path::new).collect();
    let mut below: HashMap<&Path, Vec<&str>> = HashMap::new();
    for file in &files {
        let top = Path::new(file).ancestors().find_map(|dir| known.get(dir));
        if let Some(top) = top {
            below.entry(top).or_default().push(file);
        }
    }
    let mut made = MadeBySetup::default();
    for top in &tops {
        let all = below.remove(Path::new(top)).unwrap_or_default();
        let is_other = |file: &&str| others.contains(Path::new(file));
        let has_others = all.iter().any(is_other);
        let own: Vec<&str> = all.into_iter().filter(|file| !is_other(file)).collect();
        if own.is_empty() {
            continue;
        }
        if made.entries.len() == budget.entries {
            tracing::warn!(
                "the setup made more in {} than can be left out",
                worktree.display()
            );
            break;
        }
        let bytes = own.iter().map(|file| size(&worktree.join(file))).sum();
        if top.ends_with('/') && !budget.take(own.len(), bytes) {
            // With the work of somebody in it, the directory cannot be left out.
            if !has_others {
                made.directories.push(without_slash(top));
                made.entries.push(entry(top, true));
            }
            continue;
        }
        let known = made.directories.len();
        for file in &own {
            record(&mut made, worktree, file);
        }
        let as_a_whole = made.directories.len() > known;
        if has_others {
            made.entries
                .extend(own.iter().map(|file| entry(file, as_a_whole)));
        } else {
            made.entries.push(entry(top, as_a_whole));
        }
    }
    Ok(made)
}

/// The untracked files in `worktree` that Git does not ignore, relative to it. A repository of
/// its own is one path, with `/` at the end.
pub(crate) fn untracked(worktree: &Path) -> Result<Vec<String>, Error> {
    list(worktree, &[])
}

fn list(worktree: &Path, options: &[&str]) -> Result<Vec<String>, Error> {
    git(
        worktree,
        ["ls-files", "--others", "--exclude-standard", "-z"],
    )
    .args(options)
    .entries()
}

/// Adds what is at `path` in `worktree` to `made`.
fn record(made: &mut MadeBySetup, worktree: &Path, path: &str) {
    let full = worktree.join(path);
    let path = without_slash(path);
    if let Ok(target) = fs::read_link(&full) {
        made.links.push(SharedLink { path, target });
    } else if full.is_dir() {
        // A repository of its own, in which Git does not look.
        made.directories.push(path);
    } else if let Some(sha256) = file_hash(&full) {
        made.files.push(CopiedFile { path, sha256 });
    }
}

fn without_slash(path: &str) -> PathBuf {
    PathBuf::from(path.trim_end_matches('/'))
}

fn size(path: &Path) -> u64 {
    fs::symlink_metadata(path).map_or(0, |metadata| metadata.len())
}

/// The entry for `path`, which ends with `/` if it is a directory.
fn entry(path: &str, as_a_whole: bool) -> MadeEntry {
    let mut ignore = "/".to_owned();
    for char in path.chars() {
        // They mean something in a pattern, or are dropped at its end.
        if "\\*?[ ".contains(char) {
            ignore.push('\\');
        }
        ignore.push(char);
    }
    MadeEntry { ignore, as_a_whole }
}

impl MadeBySetup {
    /// The paths of what is in `worktree` as it was recorded.
    pub(super) fn unchanged(&self, worktree: &Path) -> HashSet<PathBuf> {
        let mut paths = still_the_same(&self.files, &self.links, worktree);
        let is_there = |dir: &&PathBuf| {
            fs::symlink_metadata(worktree.join(dir)).is_ok_and(|metadata| metadata.is_dir())
        };
        paths.extend(self.directories.iter().filter(is_there).cloned());
        paths
    }
}

/// What is in the worktree of a task and no part of its change, as long as it is untracked.
#[derive(Debug, Clone, Default)]
pub(crate) struct LeftOut {
    /// The copies and links of nook, whatever is in them now.
    placed: Vec<PathBuf>,
    made: MadeBySetup,
}

impl LeftOut {
    /// `config` is what the worktree was prepared with, and `recorded` what was recorded then.
    pub(crate) fn new(config: &config::Worktree, recorded: Option<&WorktreePrepared>) -> Self {
        let made = recorded.and_then(|recorded| recorded.made.clone());
        Self {
            placed: paths(config).collect(),
            made: made.unwrap_or_default(),
        }
    }

    /// The paths of the copies and links of nook.
    pub(crate) fn placed(&self) -> &[PathBuf] {
        &self.placed
    }

    /// The directories that the setup made and of which Nook did not record every file. One can be
    /// a repository of its own.
    pub(crate) fn directories(&self) -> &[PathBuf] {
        &self.made.directories
    }

    /// The paths of what the setup made and nobody has changed in `worktree` since.
    pub(crate) fn made_in(&self, worktree: &Path) -> HashSet<PathBuf> {
        self.made.unchanged(worktree)
    }

    /// Every path that is left out now. What is [below](is_below) one of them is too.
    pub(crate) fn paths_in(&self, worktree: &Path) -> HashSet<PathBuf> {
        let mut paths = self.made_in(worktree);
        paths.extend(self.placed.iter().cloned());
        paths
    }
}

/// Whether `path` is one of `paths` or in a directory that is.
pub(crate) fn is_below(paths: &HashSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|dir| paths.contains(dir))
}

#[cfg(test)]
mod tests;
