//! Repositories that Git does not find, in what Nook keeps of a change.
//!
//! A repository can name programs that Git runs, also when somebody only asks for the status, as the
//! prompt of many shells does. A hook needs not even a line in the settings. So whoever goes into a
//! directory that the lead has written would start them. Git finds a repository by the name `.git`,
//! and a directory with a `HEAD` next to the objects is one by itself. Both get another name.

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
use crate::task_git::file_error;
use crate::worktree::walk::{Seen, walk};

const GIT: &CStr = c".git";
const HEAD: &CStr = c"HEAD";

/// What follows such a name then. If that is taken, a number follows too.
const KEPT: &str = ".kept";

/// Gives every repository in the directory `files` a name by which Git does not find it, and returns
/// all that have one, also from an earlier call that did not get to its end. A directory that the
/// user cannot read or change is opened for them.
///
/// # Errors
///
/// Fails if one cannot be renamed, or if nobody can tell which there are.
pub(super) fn hide(files: &Path) -> Result<Vec<String>, Error> {
    let mut found = Vec::new();
    let mut last = None;
    each(files, |dir, path, _| {
        if last.as_deref() != Some(path) {
            last = Some(path.to_owned());
            let names = [GIT, HEAD].into_iter().filter(|name| is_found(dir, name));
            found.extend(names.map(|name| (path.to_owned(), name)));
        }
    })?;
    // What is further down first, because its path has the names of what is above it.
    for (path, name) in found.iter().rev() {
        let at = files.join(path);
        let dir = dirs::open_below(files, &at)?;
        let kept = [name.to_bytes(), KEPT.as_bytes()].concat();
        let kept = std::ffi::CString::new(kept).expect("neither part has a zero byte");
        dirs::free_name(&dir, &kept)
            .and_then(|free| renameat(&dir, *name, &dir, &*free))
            .map_err(|error| {
                let name = OsStr::from_bytes(name.to_bytes());
                file_error(&at.join(name), &error.into())
            })?;
    }
    let mut hidden = Vec::new();
    each(files, |_, path, name| {
        let name = OsStr::from_bytes(name.to_bytes());
        let is_in_one = path.iter().any(|dir| is_kept(dir, GIT));
        if !is_in_one && [GIT, HEAD].iter().any(|of| is_kept(name, of)) {
            hidden.push(path.join(name).to_string_lossy().into_owned());
        }
    })?;
    hidden.sort();
    Ok(hidden)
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
/// and its name. What is in one directory comes together, and after that directory.
fn each(files: &Path, mut look: impl FnMut(&OwnedFd, &Path, &CStr)) -> Result<(), Error> {
    let root = dirs::existing(files)?;
    let mut folders = vec![PathBuf::new()];
    let mut failed = None;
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
                    let _ = make_writable(parent, name);
                }
                folders.push(folders[of].join(OsStr::from_bytes(name.to_bytes())));
                ControlFlow::Continue(Some(folders.len() - 1))
            }
            // Something that still runs of the lead has deleted it.
            Err(Errno::NOENT) => ControlFlow::Continue(None),
            Err(error) => {
                failed = Some((of, error));
                ControlFlow::Break(())
            }
        }
    });
    match failed {
        Some((of, error)) => Err(file_error(&files.join(&folders[of]), &error.into())),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
