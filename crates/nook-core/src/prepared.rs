//! The files and links that nook puts in a worktree when it prepares it, and those that the
//! setup makes, see [`made`].
//!
//! They are often untracked, and cleaning a task must not take them for work
//! of the agent. [`scan`] notes what each one is when the preparation ends, and
//! [`unchanged`] later finds the ones that are still exactly that. Only those
//! can be removed without losing anything.

pub(crate) mod event;
pub(crate) mod made;

use std::collections::HashSet;
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::Error;
use crate::config;
use crate::event::{CopiedFile, SharedLink, WorktreePrepared};

/// What an `earlier` preparation of `worktree` left that another one with `config`
/// does not replace: a copy that was edited or replaced since, which holds
/// somebody's work, and everything that `config` no longer names.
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

/// Adds the paths of `placed` to what `config` copies and shares.
pub(crate) fn add_paths(config: &mut config::Worktree, placed: &WorktreePrepared) {
    let known: HashSet<PathBuf> = paths(config).collect();
    let copied = placed.copied.iter().map(|file| &file.path);
    let shared = placed.shared.iter().map(|link| &link.path);
    let new = |path: &&PathBuf| !known.contains(*path);
    config.copy.extend(copied.filter(new).cloned());
    config.shared.extend(shared.filter(new).cloned());
}

/// The entries of `config` as they are in `worktree` now, and what was `kept` as it
/// was recorded. An entry that is missing, or is not what nook puts there, is left
/// out.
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

/// Whether the copy at `entry` is one of those that were `kept`.
pub(crate) fn is_kept(kept: &WorktreePrepared, entry: &Path) -> bool {
    let entry = normalized(entry);
    kept.copied.iter().any(|file| file.path == entry)
}

/// The paths of `prepared`, relative to `worktree`, that still are what was
/// recorded: a file with the same content, a link with the same target, or a directory of
/// the setup that was recorded as a whole.
pub(crate) fn unchanged(prepared: &WorktreePrepared, worktree: &Path) -> HashSet<PathBuf> {
    let mut paths = still_the_same(&prepared.copied, &prepared.shared, worktree);
    if let Some(made) = &prepared.made {
        paths.extend(made.unchanged(worktree));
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

/// The paths of the copies and links of `config`, the way git prints them.
pub(crate) fn paths(config: &config::Worktree) -> impl Iterator<Item = PathBuf> {
    config
        .copy
        .iter()
        .chain(&config.shared)
        .map(|entry| normalized(entry))
}

/// `entry` the way git prints it, without `.` components.
pub(crate) fn normalized(entry: &Path) -> PathBuf {
    entry
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect()
}

/// The hash of the regular file at `path`, or `None` if there is none or it
/// cannot be read. A symlink is not followed.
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

/// Runs `remove`, which removes `worktree`, while the prepared files and links at `paths` are
/// not in there, so that git does not have to be forced. They are deleted for good after it,
/// or put back if it fails or one of them cannot be moved. A link is moved and deleted
/// itself; its target is not touched.
///
/// `remove` gets those of `paths` that are still in there, because the system does not permit to
/// move them, such as a file in a read-only directory.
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
    // Left by a crash. It holds only unchanged copies and links.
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
        // `remove_dir_all` removes a symlink itself and never follows it.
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
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    use nook_test_support::TempHome;

    use super::set_aside;
    use crate::Error;

    #[test]
    fn a_file_that_is_not_there_any_more_stops_the_removal() {
        let home = TempHome::new();
        let worktree = home.path().join("nook-1");
        fs::create_dir(&worktree).unwrap();
        fs::write(worktree.join(".env"), "SECRET=1").unwrap();

        let removed = set_aside(&worktree, &[".env".into(), "gone".into()], |_| {
            panic!("nothing is removed")
        });

        let error = removed.unwrap_err().to_string();
        assert!(error.starts_with("could not remove gone, "), "{error}");
        assert!(worktree.join(".env").exists());
    }

    #[test]
    fn only_the_owner_can_read_what_is_set_aside_and_it_comes_back_after_a_failure() {
        let home = TempHome::new();
        let worktree = home.path().join("nook-1");
        fs::create_dir(&worktree).unwrap();
        fs::write(worktree.join(".env"), "SECRET=1").unwrap();
        let aside = home.path().join("nook-1~prepared");
        fs::create_dir(&aside).unwrap();
        fs::write(aside.join("left by a crash"), "").unwrap();

        let removed = set_aside(&worktree, &[".env".into()], |stuck| {
            assert_eq!(stuck, Vec::<PathBuf>::new());
            assert!(!worktree.join(".env").exists());
            assert_eq!(fs::read_dir(&aside).unwrap().count(), 1);
            let mode = fs::metadata(&aside).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            Err(Error::other("git refused"))
        });

        assert_eq!(removed.unwrap_err().to_string(), "git refused");
        let content = fs::read_to_string(worktree.join(".env")).unwrap();
        assert_eq!(content, "SECRET=1");
        assert!(!aside.exists());
    }
}
