//! Repositories that Git does not find, in what Nook keeps of a change.
//!
//! A repository can name programs that Git runs, also when somebody only asks for the status, as the
//! prompt of many shells does. A hook needs not even a line in the settings. So whoever goes into a
//! directory that the lead has written would start them. Git finds a repository by the name `.git`,
//! and a directory with a `HEAD` next to the objects is one by itself. Both get another name.

use std::collections::BTreeMap;
use std::ffi::{CStr, OsStr};
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, FileType, Mode, renameat, statat};
use rustix::io::Errno;

use super::dirs;
use crate::Error;
use crate::delete::make_writable;
use crate::error::describe;
use crate::task_git::file_error;
use crate::worktree::walk::{Seen, walk};

const GIT: &CStr = c".git";
const HEAD: &CStr = c"HEAD";

/// What follows such a name then. If that is taken, a number follows too.
const KEPT: &str = ".kept";

/// The repositories in a directory after [`hide`].
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Hidden {
    /// The paths of those that Git does not find, relative to the directory and sorted.
    pub(super) repositories: Vec<String>,
    /// Where Git can still find one, each a sentence.
    pub(super) problems: Vec<String>,
}

/// Gives every repository in the directory `files` a name by which Git does not find it, and returns
/// all that have one, also from an earlier call that did not get to its end. A directory that the
/// user cannot read or change is opened for them. If that does not work, as with one of another user,
/// it stays as it is and is one of the problems.
///
/// # Errors
///
/// Fails if `files` itself cannot be opened.
pub(super) fn hide(files: &Path) -> Result<Hidden, Error> {
    hide_with(files, |parent, name| make_writable(parent, name))
}

/// Does what [`hide`] says, with this way to let the user read and change a directory.
fn hide_with(
    files: &Path,
    open_up: impl Fn(&OwnedFd, &CStr) -> Result<(), Errno>,
) -> Result<Hidden, Error> {
    let mut found = Vec::new();
    let mut last = None;
    let failed = each(files, &open_up, |dir, path, _| {
        if last.as_deref() != Some(path) {
            last = Some(path.to_owned());
            let names = [GIT, HEAD].into_iter().filter(|name| is_found(dir, name));
            found.extend(names.map(|name| (path.to_owned(), name)));
        }
    })?;
    let mut still_found: Vec<(PathBuf, Errno)> = Vec::new();
    // What is further down first, because its path has the names of what is above it.
    for (path, name) in found.iter().rev() {
        let file = path.join(OsStr::from_bytes(name.to_bytes()));
        let hidden = dirs::enter(dirs::existing(files)?, path).and_then(|dir| {
            let kept = [name.to_bytes(), KEPT.as_bytes()].concat();
            let kept = std::ffi::CString::new(kept).expect("neither part has a zero byte");
            let free = dirs::free_name(&dir, &kept)?;
            renameat(&dir, *name, &dir, &*free)?;
            Ok(free)
        });
        match hidden {
            Ok(free) => {
                let now = path.join(OsStr::from_bytes(free.to_bytes()));
                for (below, _) in &mut still_found {
                    if let Ok(rest) = below.strip_prefix(&file) {
                        *below = now.join(rest);
                    }
                }
            }
            // Something that still runs of the lead has deleted it.
            Err(Errno::NOENT) => {}
            // Of a directory that nobody can look into, only that is said, because it can have none.
            Err(_) if failed.contains_key(path) => {}
            Err(error) => still_found.push((file, error)),
        }
    }
    let still_found = still_found.into_iter().map(|(path, error)| {
        format!(
            "Nook could not rename {}, so Git can find a repository there and run what its settings \
             name: {error}.",
            files.join(path).display()
        )
    });
    let mut problems: Vec<_> = still_found.collect();
    let mut repositories = Vec::new();
    // By now, what is above it can have another name.
    let failed = each(files, &open_up, |_, path, name| {
        let name = OsStr::from_bytes(name.to_bytes());
        let is_in_one = path.iter().any(|dir| is_kept(dir, GIT));
        if !is_in_one && [GIT, HEAD].iter().any(|of| is_kept(name, of)) {
            repositories.push(path.join(name).to_string_lossy().into_owned());
        }
    })?;
    repositories.sort();
    problems.extend(failed.into_iter().map(|(path, error)| {
        let error = file_error(&files.join(path), &error.into());
        format!(
            "Nook could not look at all of this, so Git can find a repository there and run what its \
             settings name: {}.",
            describe(&error)
        )
    }));
    Ok(Hidden {
        repositories,
        problems,
    })
}

/// Whether Git takes `name` in `dir` for that of a repository. The disk is asked, so this also finds
/// a name that it takes for the same one, such as `.GIT`.
fn is_found(dir: &OwnedFd, name: &CStr) -> bool {
    // What cannot be looked at can be there.
    let has = |name: &CStr| {
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW);
        !matches!(stat, Err(Errno::NOENT))
    };
    // What logs or remotes have by that name is none. The objects can be where `commondir` says.
    has(name) && (name == GIT || has(c"objects") || has(c"commondir"))
}

/// Whether `name` is what became of the name `of`.
fn is_kept(name: &OsStr, of: &CStr) -> bool {
    let rest = name.as_bytes().strip_prefix(of.to_bytes());
    rest.is_some_and(|rest| rest.starts_with(KEPT.as_bytes()))
}

/// Shows `look` everything below the directory `files`: the directory that has it, the path of that,
/// and its name. What is in one directory comes together, and after that directory. Returns the
/// directories of which not all can be seen, also after `open_up`.
fn each(
    files: &Path,
    open_up: impl Fn(&OwnedFd, &CStr) -> Result<(), Errno>,
    mut look: impl FnMut(&OwnedFd, &Path, &CStr),
) -> Result<BTreeMap<PathBuf, Errno>, Error> {
    let root = dirs::existing(files)?;
    let mut folders = vec![PathBuf::new()];
    let mut failed = BTreeMap::new();
    let _ = walk(&root, 0, &mut |of: usize, seen| {
        let seen = match seen {
            Seen::Entry { parent, name } => {
                look(parent, &folders[of], name);
                let stat = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW);
                stat.map(|stat| (parent, name, stat.st_mode))
            }
            Seen::Failed(error) => Err(error),
        };
        match seen {
            Ok((parent, name, mode)) => {
                if FileType::from_raw_mode(mode) != FileType::Directory {
                    return ControlFlow::Continue(None);
                }
                if !Mode::from_raw_mode(mode).contains(Mode::RWXU) {
                    // If that fails, so does the look into it.
                    let _ = open_up(parent, name);
                }
                folders.push(folders[of].join(OsStr::from_bytes(name.to_bytes())));
                ControlFlow::Continue(Some(folders.len() - 1))
            }
            // Something that still runs of the lead has deleted it.
            Err(Errno::NOENT) => ControlFlow::Continue(None),
            Err(error) => {
                failed.entry(folders[of].clone()).or_insert(error);
                ControlFlow::Continue(None)
            }
        }
    });
    Ok(failed)
}

#[cfg(test)]
mod tests;
