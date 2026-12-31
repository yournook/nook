//! What nook and the setup (see [`made`]) put in a worktree. It is often untracked, and cleaning a
//! task must not take it for work of the agent. Only what is [`unchanged`] since the [`scan`] can
//! be removed without losing anything.

use std::collections::HashSet;
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};

use nook_protocol::config;
use nook_protocol::event::{CopiedFile, SharedLink, WorktreePrepared};
use sha2::Digest as _;
use sha2::Sha256;

use crate::Error;

pub(crate) mod made;

/// What another preparation with `config` does not replace: a copy that was edited since, which
/// holds somebody's work, and everything that `config` no longer names.
pub(crate) fn kept(
    earlier: &WorktreePrepared,
    worktree: &Path,
    config: &config::Worktree,
) -> WorktreePrepared {
    let named = |entries: &[PathBuf], path: &Path| {
        let mut entries = entries.iter().map(|entry| normalized(entry));
        entries.any(|entry| entry == path)
    };
    let edited = |file: &CopiedFile| {
        let path = worktree.join(&file.path);
        fs::symlink_metadata(&path).is_ok() && file_hash(&path).as_ref() != Some(&file.sha256)
    };
    WorktreePrepared {
        copied: earlier
            .copied
            .iter()
            .filter(|file| edited(file) || !named(&config.copy, &file.path))
            .cloned()
            .collect(),
        shared: earlier
            .shared
            .iter()
            .filter(|link| !named(&config.shared, &link.path))
            .cloned()
            .collect(),
        made: earlier.made.clone(),
        in_submodules: earlier.in_submodules.clone(),
    }
}

pub(crate) fn add_paths(config: &mut config::Worktree, placed: &WorktreePrepared) {
    let known: HashSet<PathBuf> = paths(config).collect();
    let copied = placed.copied.iter().map(|file| &file.path);
    let shared = placed.shared.iter().map(|link| &link.path);
    let new = |path: &&PathBuf| !known.contains(*path);
    config.copy.extend(copied.filter(new).cloned());
    config.shared.extend(shared.filter(new).cloned());
}

/// What was `kept` stays as it was recorded. An entry of `config` that is missing, or is not what
/// nook puts there, is left out.
pub(crate) fn scan(
    repo: &Path,
    worktree: &Path,
    config: &config::Worktree,
    kept: &WorktreePrepared,
) -> WorktreePrepared {
    let copied = config.copy.iter().filter_map(|entry| {
        let path = normalized(entry);
        if is_kept(kept, &path) {
            return None;
        }
        Some(CopiedFile {
            path,
            sha256: file_hash(&worktree.join(entry))?,
        })
    });
    let shared = config.shared.iter().filter_map(|entry| {
        let target = repo.join(entry);
        is_link_to(&worktree.join(entry), &target).then(|| SharedLink {
            path: normalized(entry),
            target,
        })
    });
    WorktreePrepared {
        copied: kept.copied.iter().cloned().chain(copied).collect(),
        shared: kept.shared.iter().cloned().chain(shared).collect(),
        made: kept.made.clone(),
        in_submodules: kept.in_submodules.clone(),
    }
}

pub(crate) fn is_kept(kept: &WorktreePrepared, entry: &Path) -> bool {
    let entry = normalized(entry);
    kept.copied.iter().any(|file| file.path == entry)
}

/// Relative to `worktree`. A directory of the setup counts if it was recorded as a whole.
pub(crate) fn unchanged(prepared: &WorktreePrepared, worktree: &Path) -> HashSet<PathBuf> {
    let mut paths = still_the_same(&prepared.copied, &prepared.shared, worktree);
    if let Some(made) = &prepared.made {
        paths.extend(made::unchanged(made, worktree));
    }
    paths
}

fn still_the_same(files: &[CopiedFile], links: &[SharedLink], worktree: &Path) -> HashSet<PathBuf> {
    let copied = files
        .iter()
        .filter(|file| file_hash(&worktree.join(&file.path)).as_ref() == Some(&file.sha256))
        .map(|file| file.path.clone());
    let shared = links
        .iter()
        .filter(|link| is_link_to(&worktree.join(&link.path), &link.target))
        .map(|link| link.path.clone());
    copied.chain(shared).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Comparison {
    Same,
    Edited,
    /// It cannot be read, for example because too many files are open, or is gone.
    Unclear,
}

pub(crate) fn compare(
    placed: Option<&WorktreePrepared>,
    worktree: &Path,
    path: &Path,
) -> Comparison {
    let is_same = |same| {
        if same {
            Comparison::Same
        } else {
            Comparison::Edited
        }
    };
    let made = placed.and_then(|placed| placed.made.as_ref());
    // With files below it, it is a directory now.
    let copied = placed.iter().flat_map(|placed| &placed.copied);
    let mut copied = copied.chain(made.iter().flat_map(|made| &made.files));
    if let Some(file) = copied.find(|file| path.starts_with(&file.path)) {
        let full = worktree.join(&file.path);
        return match fs::symlink_metadata(&full) {
            Ok(found) if !found.is_file() => Comparison::Edited,
            _ => file_hash(&full)
                .map_or(Comparison::Unclear, |sha256| is_same(sha256 == file.sha256)),
        };
    }
    let shared = placed.iter().flat_map(|placed| &placed.shared);
    let mut shared = shared.chain(made.iter().flat_map(|made| &made.links));
    if let Some(link) = shared.find(|link| path.starts_with(&link.path)) {
        return match fs::read_link(worktree.join(&link.path)) {
            Ok(target) => is_same(target == link.target),
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => Comparison::Edited,
            Err(_) => Comparison::Unclear,
        };
    }
    // Nothing says which files these directories had.
    let mut directories = made.iter().flat_map(|made| &made.directories);
    if directories.any(|directory| directory == path) {
        return fs::symlink_metadata(worktree.join(path))
            .map_or(Comparison::Unclear, |found| is_same(found.is_dir()));
    }
    Comparison::Edited
}

pub(crate) fn paths(config: &config::Worktree) -> impl Iterator<Item = PathBuf> {
    config
        .copy
        .iter()
        .chain(&config.shared)
        .map(|entry| normalized(entry))
}

/// Without `.` components, as git prints it.
pub(crate) fn normalized(entry: &Path) -> PathBuf {
    entry
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect()
}

/// `None` if there is no regular file or it cannot be read. A symlink is not followed.
pub(crate) fn file_hash(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path).ok()?, &mut hasher).ok()?;
    Some(format!("{:x}", hasher.finalize()))
}

pub(crate) fn is_link_to(path: &Path, target: &Path) -> bool {
    fs::read_link(path).is_ok_and(|actual| actual == target)
}

/// Runs `remove` while the prepared `paths` are not in `worktree`, so that git does not have to be
/// forced. They are deleted after it, or put back if it fails or one of them cannot be moved.
///
/// `remove` gets those of `paths` that the system does not permit to move, such as a file in a
/// read-only directory.
pub(crate) fn set_aside(
    worktree: &Path,
    paths: &[PathBuf],
    remove: impl FnOnce(&[PathBuf]) -> Result<(), Error>,
) -> Result<(), Error> {
    if paths.is_empty() {
        return remove(&[]);
    }
    let mut dir = worktree.as_os_str().to_owned();
    // A branch name cannot contain `~`, so no worktree has this path.
    dir.push("~prepared");
    let dir = PathBuf::from(dir);
    let failed = |path: &Path, source| {
        Error::failed(
            format!(
                "could not remove {}, so the worktree was not removed",
                path.display()
            ),
            source,
        )
    };
    // Left by a crash, with unchanged copies and links only.
    match fs::remove_dir_all(&dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(failed(&dir, error)),
        _ => {}
    }
    DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| failed(&dir, error))?;
    let mut moved = Vec::new();
    let mut stuck = Vec::new();
    let removed = paths
        .iter()
        .try_for_each(|path| {
            let aside = dir.join(moved.len().to_string());
            match fs::rename(worktree.join(path), &aside) {
                Ok(()) => moved.push((aside, path)),
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    stuck.push(path.clone());
                }
                Err(error) => return Err(failed(path, error)),
            }
            Ok(())
        })
        .and_then(|()| remove(&stuck));
    if removed.is_ok() {
        // `remove_dir_all` never follows a symlink.
        if let Err(error) = fs::remove_dir_all(&dir) {
            tracing::warn!(%error, "could not remove {}", dir.display());
        }
        return Ok(());
    }
    for (aside, path) in moved {
        if let Err(error) = fs::rename(&aside, worktree.join(path)) {
            tracing::warn!(%error, "could not move {} back to {}", aside.display(), path.display());
        }
    }
    // Fails if something could not be put back, and then keeps it.
    let _ = fs::remove_dir(&dir);
    removed
}

#[cfg(test)]
mod tests;
