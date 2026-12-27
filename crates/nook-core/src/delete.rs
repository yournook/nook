//! Deleting a directory that a program of a task has filled.
//!
//! Such a program can leave directories that it made read-only, as Go does with its modules, and
//! links to anywhere. So each directory is opened from the one that has it, without following a
//! link, and gets the permission to be emptied first.

#[cfg(not(target_os = "linux"))]
mod macos;

use std::ffi::{CStr, OsStr};
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};
use rustix::io::Errno;
use rustix::path::Arg;

#[cfg(not(target_os = "linux"))]
pub(crate) use self::macos::make_writable;

/// How a directory is opened, so that a link in its place is an error.
pub(crate) const NO_LINK: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// How many of the files that could not be deleted are named.
const NAMED: usize = 3;

/// What became of files that were to be deleted. One that cannot be deleted does not keep the
/// others.
#[derive(Debug, Default)]
pub(crate) struct Deletion {
    /// How many files and directories are gone.
    pub(crate) removed: u64,
    /// How many bytes they had on the disk. Those of a file count with its last link.
    pub(crate) freed: u64,
    /// The first of those that could not be deleted, with the reasons.
    left: Vec<(PathBuf, Errno)>,
    number_left: usize,
}

/// Deletes `path`, if it is there, with everything in it. A link is deleted itself, also if it
/// takes the place of a directory meanwhile.
///
/// Fails if something is left, with the reason of the first file.
pub(crate) fn remove_all(path: &Path) -> io::Result<()> {
    let mut deletion = Deletion::default();
    deletion.delete(path);
    match deletion.left.first() {
        Some(&(_, error)) => Err(error.into()),
        None => Ok(()),
    }
}

impl Deletion {
    /// Deletes `path` as [`remove_all`] does.
    pub(crate) fn delete(&mut self, path: &Path) {
        self.remove(CWD, path, path);
    }

    /// Deletes everything in the directory `dir` except the entry `kept`.
    pub(crate) fn delete_others(&mut self, dir: &Path, kept: &CStr) {
        let emptied = make_writable(CWD, dir)
            .and_then(|()| openat(CWD, dir, NO_LINK, Mode::empty()))
            .and_then(|opened| self.empty(&opened, dir, Some(kept)));
        if let Err(error) = emptied {
            self.keep(dir, error);
        }
    }

    /// The first files that could not be deleted, each with the reason, and how many others there
    /// are. `None` if everything is gone.
    pub(crate) fn left(&self) -> Option<String> {
        let mut parts: Vec<String> = { self.left.iter() }
            .map(|(path, error)| {
                let path = path.to_string_lossy().replace(char::is_control, "?");
                format!("{path}: {}", io::Error::from(*error))
            })
            .collect();
        if self.number_left > NAMED {
            parts.push(format!("and {} more", self.number_left - NAMED));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    fn keep(&mut self, path: &Path, error: Errno) {
        self.number_left += 1;
        if self.number_left <= NAMED {
            self.left.push((path.to_owned(), error));
        }
    }

    /// Deletes the entry `name` of `parent`, whose path is `path`. Returns whether it is gone, also
    /// if somebody else has deleted it.
    fn remove(&mut self, parent: impl AsFd, name: impl Arg + Copy, path: &Path) -> bool {
        match self.try_to_remove(parent, name, path) {
            Ok(is_gone) => is_gone,
            Err(Errno::NOENT) => true,
            Err(error) => {
                self.keep(path, error);
                false
            }
        }
    }

    /// Returns whether the entry is gone. A directory is not if something in it is left.
    fn try_to_remove(
        &mut self,
        parent: impl AsFd,
        name: impl Arg + Copy,
        path: &Path,
    ) -> Result<bool, Errno> {
        let found = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let is_dir = FileType::from_raw_mode(found.st_mode) == FileType::Directory;
        if is_dir {
            make_writable(&parent, name)?;
            let dir = openat(&parent, name, NO_LINK, Mode::empty())?;
            if !self.empty(&dir, path, None)? {
                return Ok(false);
            }
            unlinkat(&parent, name, AtFlags::REMOVEDIR)?;
        } else {
            unlinkat(&parent, name, AtFlags::empty())?;
        }
        self.removed += 1;
        if is_dir || found.st_nlink == 1 {
            // A block has this size here, whatever the disk has.
            self.freed += u64::try_from(found.st_blocks).unwrap_or_default() * 512;
        }
        Ok(true)
    }

    /// Deletes everything in `dir`, whose path is `path`, except `kept`. Returns whether it is gone.
    fn empty(&mut self, dir: &OwnedFd, path: &Path, kept: Option<&CStr>) -> Result<bool, Errno> {
        let mut is_empty = true;
        for name in names_in(dir)? {
            if Some(&*name) != kept {
                let path = path.join(OsStr::from_bytes(name.to_bytes()));
                is_empty &= self.remove(dir, &*name, &path);
            }
        }
        Ok(is_empty)
    }
}

/// The names in `dir`, read before anything there changes.
fn names_in(dir: &OwnedFd) -> Result<Vec<std::ffi::CString>, Errno> {
    let names = Dir::read_from(dir)?.map(|entry| Ok(entry?.file_name().to_owned()));
    let mut names: Vec<_> = names.collect::<Result<_, Errno>>()?;
    names.retain(|name| ![c".", c".."].contains(&&**name));
    Ok(names)
}

/// Lets the user list and change the directory `name` in `parent`. It never does that to what a
/// link leads to, and fails for anything else than a directory.
#[cfg(target_os = "linux")]
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    use std::os::fd::AsRawFd as _;

    // Linux cannot change the mode of a path without following a link. This opens the
    // directory also without a permission for it, but only its name in `/proc` can be used then.
    let dir = openat(parent, name, NO_LINK.union(OFlags::PATH), Mode::empty())?;
    let name = format!("/proc/self/fd/{}", dir.as_raw_fd());
    rustix::fs::chmod(name, Mode::RWXU)
}

#[cfg(test)]
mod tests;
