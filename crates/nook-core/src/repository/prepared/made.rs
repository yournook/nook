//! What `worktree.setup` made and Git does not ignore. It is no part of the change of the task
//! while it is as [`find`] recorded it.
//!
//! Of a directory that does not fit into the [`Budget`], only the path is recorded, because reading
//! every file of a `node_modules` before each gate would be slow. Nothing in it is a part of the
//! change.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use nook_protocol::config;
use nook_protocol::event::{CopiedFile, MadeBySetup, MadeEntry, SharedLink, WorktreePrepared};

use super::{file_hash, paths, still_the_same};
use crate::Error;
use crate::repository::git::git;
use crate::repository::task_git::ignored::Ignored;

#[derive(Debug, Clone, Copy)]
struct Budget {
    /// Only in directories of which every file is recorded.
    files: usize,
    bytes: u64,
    /// Limited, because Git compares each new file with each of them. The rest is a part of the
    /// change.
    entries: usize,
}

const BUDGET: Budget = Budget {
    files: 500,
    bytes: 16 * 1024 * 1024,
    entries: 1000,
};

impl Budget {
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
            // A directory with work of somebody cannot be left out.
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

/// Relative to `worktree`. A repository of its own is one path, with `/` at the end.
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

fn record(made: &mut MadeBySetup, worktree: &Path, path: &str) {
    let full = worktree.join(path);
    let path = without_slash(path);
    if let Ok(target) = fs::read_link(&full) {
        made.links.push(SharedLink { path, target });
    } else if full.is_dir() {
        // Git does not look into a repository of its own.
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

pub(super) fn unchanged(made: &MadeBySetup, worktree: &Path) -> HashSet<PathBuf> {
    let mut paths = still_the_same(&made.files, &made.links, worktree);
    let is_there = |dir: &&PathBuf| {
        fs::symlink_metadata(worktree.join(dir)).is_ok_and(|metadata| metadata.is_dir())
    };
    paths.extend(made.directories.iter().filter(is_there).cloned());
    paths
}

/// What is untracked in the worktree of a task and no part of its change.
#[derive(Debug, Clone, Default)]
pub(crate) struct LeftOut {
    /// Copies and links of nook, also if they were edited.
    placed: Vec<PathBuf>,
    made: MadeBySetup,
    ignored: Ignored,
}

impl LeftOut {
    /// `ignored` is what was noted before a teardown began. Whoever commits gets it from
    /// [`History::left_out`](crate::records::task::history::History::left_out).
    pub(crate) fn new(
        config: &config::Worktree,
        recorded: Option<&WorktreePrepared>,
        ignored: Ignored,
    ) -> Self {
        let made = recorded.and_then(|recorded| recorded.made.clone());
        Self {
            placed: paths(config).collect(),
            made: made.unwrap_or_default(),
            ignored,
        }
    }

    /// Without the copies and links of nook that somebody changed since, and with what was
    /// `ignored` once.
    pub(crate) fn unchanged(
        recorded: Option<&WorktreePrepared>,
        worktree: &Path,
        ignored: Ignored,
    ) -> Self {
        let placed = recorded.map_or_default(|recorded| {
            still_the_same(&recorded.copied, &recorded.shared, worktree)
        });
        let made = recorded.and_then(|recorded| recorded.made.clone());
        Self {
            placed: placed.into_iter().collect(),
            made: made.unwrap_or_default(),
            ignored,
        }
    }

    pub(crate) fn ignored(&self) -> &Ignored {
        &self.ignored
    }

    pub(crate) fn placed(&self) -> &[PathBuf] {
        &self.placed
    }

    pub(crate) fn made_in(&self, worktree: &Path) -> HashSet<PathBuf> {
        unchanged(&self.made, worktree)
    }

    /// Tells whether something untracked in `worktree` is left out.
    pub(crate) fn untracked_in(&self, worktree: &Path) -> impl Fn(&Path) -> bool {
        let mut paths = self.made_in(worktree);
        paths.extend(self.placed.iter().cloned());
        move |path| is_below(&paths, path) || self.ignored.has(path)
    }
}

pub(crate) fn is_below(paths: &HashSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|dir| paths.contains(dir))
}

#[cfg(test)]
mod tests;
