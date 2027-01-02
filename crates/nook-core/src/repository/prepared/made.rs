//! What `worktree.setup` made and Git does not ignore. It is no part of the change of the task
//! while it is as [`find`] recorded it.
//!
//! Of a directory that does not fit into the [`Budget`], only the path is recorded, because reading
//! every file of a `node_modules` before each gate would be slow. Nothing in it is a part of the
//! change.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use nook_protocol::config;
use nook_protocol::event::{CopiedFile, MadeBySetup, MadeEntry, SharedLink, WorktreePrepared};
use rustix::fs::OFlags;

use super::{file_hash, paths, still_the_same};
use crate::Error;
use crate::repository::git::git;

#[derive(Debug, Clone, Copy)]
struct Budget {
    /// Only in directories of which every file is recorded.
    files: usize,
    bytes: u64,
    /// Limited, because Git gets each path as an argument. The rest is a part of the change.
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
}

impl LeftOut {
    pub(crate) fn new(config: &config::Worktree, recorded: Option<&WorktreePrepared>) -> Self {
        let made = recorded.and_then(|recorded| recorded.made.clone());
        Self {
            placed: paths(config).collect(),
            made: made.unwrap_or_default(),
        }
    }

    pub(crate) fn placed(&self) -> &[PathBuf] {
        &self.placed
    }

    pub(crate) fn made_in(&self, worktree: &Path) -> HashSet<PathBuf> {
        unchanged(&self.made, worktree)
    }

    /// This is not all that [`is_left_out`].
    pub(crate) fn paths_in(&self, worktree: &Path) -> HashSet<PathBuf> {
        let mut paths = self.made_in(worktree);
        paths.extend(self.placed.iter().cloned());
        paths
    }
}

/// For a `path` in the `worktree` that is untracked: whether it is one of `paths` or below one, or
/// macOS wrote it by itself.
pub(crate) fn is_left_out(worktree: &Path, paths: &HashSet<PathBuf>, path: &Path) -> bool {
    is_below(paths, path) || is_from_system(&worktree.join(path))
}

pub(crate) fn is_below(paths: &HashSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|dir| paths.contains(dir))
}

/// The names of what macOS writes, for `git add`. Anybody can give a file such a name.
pub(crate) const NAMES_OF_SYSTEM: [&str; 2] = ["**/.DS_Store", "**/._*"];

/// Whether `path` has one of [`NAMES_OF_SYSTEM`], and something else in it than macOS writes.
pub(crate) fn has_only_name_of_system(path: &Path) -> bool {
    start_from_system(path).is_some_and(|start| !starts_with(path, start))
}

fn is_from_system(path: &Path) -> bool {
    start_from_system(path).is_some_and(|start| starts_with(path, start))
}

/// The first bytes of a file with the name of `path` if macOS wrote it by itself. The Finder writes
/// `.DS_Store`, and macOS writes `._name`, an `AppleDouble` file, beside a file on a disk that cannot
/// keep its attributes.
fn start_from_system(path: &Path) -> Option<&'static [u8]> {
    let name = path.file_name()?.to_str()?;
    if name == ".DS_Store" {
        Some(b"\0\0\0\x01Bud1")
    } else if name.starts_with("._") {
        Some(b"\0\x05\x16\x07")
    } else {
        None
    }
}

/// `false` for what cannot be read, and for what is no file.
fn starts_with(path: &Path, start: &[u8]) -> bool {
    // A pipe would wait for a writer.
    let flags = OFlags::NONBLOCK | OFlags::NOFOLLOW;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path);
    let mut there = vec![0; start.len()];
    file.is_ok_and(|mut file| file.read_exact(&mut there).is_ok()) && there == start
}

#[cfg(test)]
mod tests;
