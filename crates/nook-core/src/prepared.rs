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

/// What [`compare`] says about a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Comparison {
    /// It is as recorded.
    Same,
    /// It is something else, for certain.
    Edited,
    /// It cannot be read now, for example because too many files are open, or is gone meanwhile.
    Unclear,
}

/// Compares what is at `path` in `worktree` with what was `placed`, which has also what the setup
/// made. Unlike [`unchanged`], it tells what was edited from what could not be read.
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
            // It is no link.
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => Comparison::Edited,
            Err(_) => Comparison::Unclear,
        };
    }
    // Nothing says which files these had, so one below them is not known.
    let mut directories = made.iter().flat_map(|made| &made.directories);
    if directories.any(|directory| directory == path) {
        return fs::symlink_metadata(worktree.join(path))
            .map_or(Comparison::Unclear, |found| is_same(found.is_dir()));
    }
    // Nook put nothing there, so it is of somebody else, whatever is in it.
    Comparison::Edited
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
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::PathBuf;

    use nook_test_support::TempHome;

    use super::{Comparison, compare, file_hash, set_aside};
    use crate::Error;
    use crate::event::{CopiedFile, MadeBySetup, SharedLink, WorktreePrepared};

    /// "Edited" gives up a rule for good, so it needs a comparison that worked.
    #[test]
    fn only_what_was_compared_counts_as_edited() {
        use Comparison::{Edited, Same, Unclear};
        let home = TempHome::new();
        let path = |name: &str| home.path().join(name);
        fs::write(path(".env"), "TOKEN=1\n").unwrap();
        let placed = WorktreePrepared {
            copied: vec![CopiedFile {
                path: ".env".into(),
                sha256: file_hash(&path(".env")).unwrap(),
            }],
            shared: vec![SharedLink {
                path: "target".into(),
                target: "/repo/target".into(),
            }],
            ..WorktreePrepared::default()
        };
        let look = |name: &str| compare(Some(&placed), home.path(), name.as_ref());

        assert_eq!(look(".env"), Same);
        fs::set_permissions(path(".env"), fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(look(".env"), Unclear);
        fs::remove_file(path(".env")).unwrap();
        assert_eq!(look(".env"), Unclear);
        fs::write(path(".env"), "TOKEN=2\n").unwrap();
        assert_eq!(look(".env"), Edited);
        fs::remove_file(path(".env")).unwrap();
        symlink("elsewhere", path(".env")).unwrap();
        assert_eq!(look(".env"), Edited);
        fs::remove_file(path(".env")).unwrap();
        fs::create_dir(path(".env")).unwrap();
        assert_eq!(look(".env/new"), Edited);

        assert_eq!(look("target"), Unclear);
        symlink("/repo/target", path("target")).unwrap();
        assert_eq!(look("target"), Same);
        fs::remove_file(path("target")).unwrap();
        symlink("/elsewhere", path("target")).unwrap();
        assert_eq!(look("target"), Edited);
        fs::remove_file(path("target")).unwrap();
        fs::create_dir(path("target")).unwrap();
        assert_eq!(look("target/built"), Edited);

        assert_eq!(look("never-copied"), Edited);
        assert_eq!(
            compare(None, home.path(), ".env".as_ref()),
            Edited,
            "Nook put nothing there"
        );
    }

    /// The settings can name a file that the repository lacks and the setup makes.
    #[test]
    fn what_the_setup_made_counts_as_edited_only_if_it_was_compared_too() {
        use Comparison::{Edited, Same, Unclear};
        let home = TempHome::new();
        let path = |name: &str| home.path().join(name);
        fs::write(path(".env"), "TOKEN=1\n").unwrap();
        symlink("/cache", path("cache")).unwrap();
        fs::create_dir(path("modules")).unwrap();
        let made = MadeBySetup {
            files: vec![CopiedFile {
                path: ".env".into(),
                sha256: file_hash(&path(".env")).unwrap(),
            }],
            links: vec![SharedLink {
                path: "cache".into(),
                target: "/cache".into(),
            }],
            directories: vec!["modules".into()],
            ..MadeBySetup::default()
        };
        let placed = WorktreePrepared {
            made: Some(made),
            ..WorktreePrepared::default()
        };
        let look = |name: &str| compare(Some(&placed), home.path(), name.as_ref());

        for name in [".env", "cache", "modules/"] {
            assert_eq!(look(name), Same, "{name}");
        }
        assert_eq!(look("modules/new"), Edited);
        fs::set_permissions(path(".env"), fs::Permissions::from_mode(0o000)).unwrap();
        fs::remove_file(path("cache")).unwrap();
        fs::remove_dir(path("modules")).unwrap();
        for name in [".env", "cache", "modules"] {
            assert_eq!(look(name), Unclear, "{name}");
        }
        fs::remove_file(path(".env")).unwrap();
        for name in [".env", "cache", "modules"] {
            fs::write(path(name), "mine\n").unwrap();
            assert_eq!(look(name), Edited, "{name}");
        }
    }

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
