//! The files and links that nook puts in a worktree when it prepares it.
//!
//! They are often untracked, and cleaning a task must not take them for work
//! of the agent. [`scan`] notes what each one is when the preparation ends, and
//! [`unchanged`] later finds the ones that are still exactly that. Only those
//! can be removed without losing anything.

use std::collections::HashSet;
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::Error;
use crate::config;
use crate::event::{CopiedFile, SharedLink, WorktreePrepared};

/// The entries of `config` as they are in `worktree` now. An entry that is
/// missing, or is not what nook puts there, is left out.
pub(crate) fn scan(repo: &Path, worktree: &Path, config: &config::Worktree) -> WorktreePrepared {
    let copied = config.copy.iter().filter_map(|entry| {
        Some(CopiedFile {
            path: normalized(entry),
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
        copied: copied.collect(),
        shared: shared.collect(),
    }
}

/// The paths of `prepared`, relative to `worktree`, that still are what was
/// recorded: a file with the same content, or a link with the same target.
pub(crate) fn unchanged(prepared: &WorktreePrepared, worktree: &Path) -> HashSet<PathBuf> {
    let copied = prepared
        .copied
        .iter()
        .filter(|file| file_hash(&worktree.join(&file.path)).as_ref() == Some(&file.sha256))
        .map(|file| file.path.clone());
    let shared = prepared
        .shared
        .iter()
        .filter(|link| is_link_to(&worktree.join(&link.path), &link.target))
        .map(|link| link.path.clone());
    copied.chain(shared).collect()
}

/// The paths of the copies and links of `config`, the way git prints them.
pub(crate) fn paths(config: &config::Worktree) -> impl Iterator<Item = PathBuf> {
    config
        .copy
        .iter()
        .chain(&config.shared)
        .map(|entry| normalized(entry))
}

/// `entry` the way git prints it, without `.` components.
fn normalized(entry: &Path) -> PathBuf {
    entry
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect()
}

/// The hash of the regular file at `path`, or `None` if there is none or it
/// cannot be read. A symlink is not followed.
fn file_hash(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path).ok()?, &mut hasher).ok()?;
    Some(format!("{:x}", hasher.finalize()))
}

fn is_link_to(path: &Path, target: &Path) -> bool {
    fs::read_link(path).is_ok_and(|actual| actual == target)
}

/// Prepared files and links moved out of a worktree, so that git removes the
/// worktree without being forced to. They can be put back if git refuses.
#[derive(Debug)]
pub(crate) struct SetAside {
    worktree: PathBuf,
    dir: PathBuf,
    /// The paths in the worktree. Each is stored in `dir` under its index.
    paths: Vec<PathBuf>,
}

impl SetAside {
    /// Moves `paths` out of `worktree` into a directory next to it. A link is
    /// moved itself; its target is not touched. If a move fails, the paths
    /// already moved are put back.
    pub(crate) fn new(worktree: &Path, paths: Vec<PathBuf>) -> Result<Self, Error> {
        let mut dir = worktree.as_os_str().to_owned();
        // A branch name cannot contain `~`, so no worktree has this path.
        dir.push("~prepared");
        let mut aside = Self {
            worktree: worktree.to_path_buf(),
            dir: dir.into(),
            paths: Vec::new(),
        };
        if paths.is_empty() {
            return Ok(aside);
        }
        let failed = |path: &Path, source| Error::RemovePrepared {
            path: path.to_path_buf(),
            source,
        };
        // Left by a crash. It holds only unchanged copies and links.
        match fs::remove_dir_all(&aside.dir) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(failed(&aside.dir, error));
            }
            _ => {}
        }
        DirBuilder::new()
            .mode(0o700)
            .create(&aside.dir)
            .map_err(|error| failed(&aside.dir, error))?;
        for path in paths {
            let to = aside.dir.join(aside.paths.len().to_string());
            if let Err(error) = fs::rename(worktree.join(&path), to) {
                aside.restore();
                return Err(failed(&path, error));
            }
            aside.paths.push(path);
        }
        Ok(aside)
    }

    /// Puts everything back where it was.
    pub(crate) fn restore(self) {
        for (index, path) in self.paths.iter().enumerate() {
            let from = self.dir.join(index.to_string());
            if let Err(error) = fs::rename(&from, self.worktree.join(path)) {
                tracing::warn!(%error, "could not move {} back to {}", from.display(), path.display());
            }
        }
        // Fails if something could not be put back, and then keeps it.
        let _ = fs::remove_dir(&self.dir);
    }

    /// Deletes everything for good, after the worktree is gone.
    pub(crate) fn delete(self) {
        if self.paths.is_empty() {
            return;
        }
        // `remove_dir_all` removes a symlink itself and never follows it.
        if let Err(error) = fs::remove_dir_all(&self.dir) {
            tracing::warn!(%error, "could not remove {}", self.dir.display());
        }
    }
}
