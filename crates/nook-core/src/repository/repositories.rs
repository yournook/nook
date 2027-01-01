//! The Git repositories that a person may want to register. This reads folders only and never runs
//! Git, so it is cheap enough to run when a list is opened.
//!
//! A repository is a folder with a `.git` directory. A linked worktree has a `.git` file, and a
//! submodule is inside a repository, so neither is offered.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// Levels below the home directory, enough for `~/work/company/team/app`.
const MAX_DEPTH: usize = 4;

/// Keeps a huge tree of folders or a slow network disk from holding up the list for long.
const MAX_DIRECTORIES: usize = 5_000;

/// These folders can be huge, at any depth.
const SKIPPED: [&str; 2] = ["node_modules", "target"];

/// macOS asks the user before a program may read some of these, and the others hold no code. A
/// folder of the same name deeper down is searched.
const SKIPPED_IN_HOME: [&str; 9] = [
    "Library",
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

/// Sorted by path. `registered` are the Git directories of the projects. The folders next to their
/// repositories are searched too, even outside `home`, because a person who keeps one repository in
/// a folder keeps others there. A repository inside another one is not offered.
#[must_use]
pub fn find(home: &Path, registered: &[PathBuf]) -> Vec<PathBuf> {
    find_with(home, registered, MAX_DIRECTORIES)
}

fn find_with(home: &Path, registered: &[PathBuf], max_directories: usize) -> Vec<PathBuf> {
    let mut search = Search {
        found: BTreeMap::new(),
        remaining: max_directories,
    };
    // The neighbours first, so that the limit never leaves them out.
    let neighbours: BTreeSet<&Path> = registered
        .iter()
        .filter_map(|git_dir| git_dir.parent()?.parent())
        .collect();
    // The registry holds paths with their links resolved.
    let resolved_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    for folder in neighbours {
        for child in search.children(folder, folder == resolved_home) {
            if is_repository(&child) {
                search.found(child);
            }
        }
    }
    // Level by level, so that the nearest repositories are found before the limit.
    let mut level = vec![home.to_path_buf()];
    for depth in 1..=MAX_DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            for child in search.children(folder, depth == 1 && folder == home) {
                if is_repository(&child) {
                    search.found(child);
                } else {
                    next.push(child);
                }
            }
        }
        level = next;
    }
    let mut folders: Vec<PathBuf> = search
        .found
        .into_values()
        .filter(|folder| !is_registered(folder, registered))
        .collect();
    folders.sort();
    folders
}

struct Search {
    /// By their path with the links resolved, so that one with two paths is offered once.
    found: BTreeMap<PathBuf, PathBuf>,
    remaining: usize,
}

impl Search {
    fn found(&mut self, folder: PathBuf) {
        let key = fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        self.found.entry(key).or_insert(folder);
    }

    /// Empty if `folder` cannot be read or the limit is reached. `in_home` says that it is the home
    /// directory.
    fn children(&mut self, folder: &Path, in_home: bool) -> Vec<PathBuf> {
        if self.remaining == 0 {
            return Vec::new();
        }
        self.remaining -= 1;
        let Ok(entries) = fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut children: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            // The type of the link itself, so that a link is not followed.
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter(|entry| !is_skipped(&entry.file_name(), in_home))
            .map(|entry| entry.path())
            .collect();
        children.sort();
        children
    }
}

fn is_skipped(name: &OsStr, in_home: bool) -> bool {
    let name = name.to_string_lossy();
    name.starts_with('.')
        || SKIPPED.contains(&&*name)
        || (in_home && SKIPPED_IN_HOME.contains(&&*name))
}

fn is_repository(folder: &Path) -> bool {
    fs::symlink_metadata(folder.join(".git")).is_ok_and(|found| found.is_dir())
}

fn is_registered(folder: &Path, registered: &[PathBuf]) -> bool {
    let git_dir = folder.join(".git");
    registered.contains(&git_dir)
        || fs::canonicalize(&git_dir).is_ok_and(|resolved| registered.contains(&resolved))
}

#[cfg(test)]
mod tests;
