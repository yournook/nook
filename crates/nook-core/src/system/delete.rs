//! Deleting a directory that a program of a task has filled.
//!
//! Such a program can leave read-only directories, as Go does with its modules, links to anywhere,
//! and directories of any depth, see [`Descent`]. So each directory is opened from the one that has
//! it, without following a link, and gets the permission to be emptied first.

#[cfg(not(target_os = "linux"))]
mod macos;

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::mem::replace;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};
use rustix::io::Errno;
use rustix::path::Arg;

#[cfg(not(target_os = "linux"))]
pub(crate) use self::macos::make_writable;
use crate::system::descent::Descent;

/// Opening a directory fails if a link is in its place.
pub(crate) const NO_LINK: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

const NAMED: usize = 3;

/// One file that cannot be deleted does not keep the others.
#[derive(Debug, Default)]
pub(crate) struct Deletion {
    pub(crate) removed: u64,
    /// Bytes on the disk. Those of a file count with its last link.
    pub(crate) freed: u64,
    left: Vec<(PathBuf, Errno)>,
    number_left: usize,
}

/// A link is deleted itself, also if it takes the place of a directory meanwhile. Fails if
/// something is left, with the reason of the first file.
pub(crate) fn remove_all(path: &Path) -> io::Result<()> {
    let mut deletion = Deletion::default();
    deletion.delete(path);
    match deletion.left.first() {
        Some(&(_, error)) => Err(error.into()),
        None => Ok(()),
    }
}

impl Deletion {
    pub(crate) fn delete(&mut self, path: &Path) {
        self.remove(CWD, path, path);
    }

    pub(crate) fn delete_others(&mut self, dir: &Path, kept: &[&CStr]) {
        let emptied = make_writable(CWD, dir)
            .and_then(|()| openat(CWD, dir, NO_LINK, Mode::empty()))
            .and_then(|opened| self.empty(&opened, dir, kept));
        if let Err(error) = emptied {
            self.keep(dir, error);
        }
    }

    pub(crate) fn keep(&mut self, path: &Path, error: Errno) {
        self.number_left += 1;
        if self.number_left <= NAMED {
            self.left.push((path.to_owned(), error));
        }
    }

    /// The first files that are left, each with the reason, and the number of the others. `None` if
    /// everything is gone.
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

    pub(crate) fn remove(&mut self, parent: impl AsFd, name: impl Arg + Copy, path: &Path) {
        let removed = self.unlink(&parent, name).and_then(|dir| match dir {
            Some((dir, freed)) if self.empty(&dir, path, &[])? => {
                self.remove_dir(parent, name, freed)
            }
            _ => Ok(()),
        });
        self.is_gone(path, removed);
    }

    fn is_gone(&mut self, path: &Path, removed: Result<(), Errno>) -> bool {
        match removed {
            Ok(()) | Err(Errno::NOENT) => true,
            Err(error) => {
                self.keep(path, error);
                false
            }
        }
    }

    fn unlink(
        &mut self,
        parent: impl AsFd,
        name: impl Arg + Copy,
    ) -> Result<Option<(OwnedFd, u64)>, Errno> {
        let found = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        // `st_blocks` counts blocks of 512 bytes, whatever the disk has.
        let bytes = u64::try_from(found.st_blocks).unwrap_or_default() * 512;
        if FileType::from_raw_mode(found.st_mode) == FileType::Directory {
            make_writable(&parent, name)?;
            let dir = openat(&parent, name, NO_LINK, Mode::empty())?;
            return Ok(Some((dir, bytes)));
        }
        unlinkat(&parent, name, AtFlags::empty())?;
        self.removed += 1;
        if found.st_nlink == 1 {
            self.freed += bytes;
        }
        Ok(None)
    }

    fn remove_dir(&mut self, parent: impl AsFd, name: impl Arg, freed: u64) -> Result<(), Errno> {
        unlinkat(parent, name, AtFlags::REMOVEDIR)?;
        self.removed += 1;
        self.freed += freed;
        Ok(())
    }

    fn empty(&mut self, dir: &OwnedFd, path: &Path, kept: &[&CStr]) -> Result<bool, Errno> {
        let mut names = names_in(dir)?;
        names.retain(|name| !kept.contains(&&**name));
        let mut way = Descent::new(dir);
        let mut path = path.to_owned();
        let mut level = Level::new(names, 0);
        let mut above = Vec::new();
        loop {
            if let Some(name) = level.names.next() {
                path.push(OsStr::from_bytes(name.to_bytes()));
                match self.go_into(&mut way, &name) {
                    Ok(Some(inner)) => {
                        above.push(replace(&mut level, inner));
                        continue;
                    }
                    removed => level.is_empty &= self.is_gone(&path, removed.map(drop)),
                }
            } else {
                let Some((outer, name)) = above.pop().zip(way.leave()) else {
                    return Ok(level.is_empty);
                };
                let inner = replace(&mut level, outer);
                let is_gone = inner.is_empty && {
                    let here = way.here();
                    let removed = here.and_then(|here| self.remove_dir(here, &*name, inner.freed));
                    self.is_gone(&path, removed)
                };
                if !is_gone {
                    level.is_empty = false;
                }
            }
            path.pop();
        }
    }

    fn go_into(&mut self, way: &mut Descent<'_>, name: &CStr) -> Result<Option<Level>, Errno> {
        let Some((dir, freed)) = self.unlink(way.here()?, name)? else {
            return Ok(None);
        };
        let names = names_in(&dir)?;
        way.enter(name, dir)?;
        Ok(Some(Level::new(names, freed)))
    }
}

struct Level {
    names: std::vec::IntoIter<CString>,
    is_empty: bool,
    freed: u64,
}

impl Level {
    fn new(names: Vec<CString>, freed: u64) -> Self {
        Self {
            names: names.into_iter(),
            is_empty: true,
            freed,
        }
    }
}

pub(crate) fn names_in(dir: &OwnedFd) -> Result<Vec<CString>, Errno> {
    let names = Dir::read_from(dir)?.map(|entry| Ok(entry?.file_name().to_owned()));
    let mut names: Vec<_> = names.collect::<Result<_, Errno>>()?;
    names.retain(|name| ![c".", c".."].contains(&&**name));
    Ok(names)
}

/// Never changes what a link leads to. Fails for anything else than a directory.
#[cfg(target_os = "linux")]
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    use std::os::fd::AsRawFd as _;

    // Linux cannot change the mode of a path without following a link. This opens the directory
    // also without a permission, but then only its name in `/proc` can be used.
    let dir = openat(parent, name, NO_LINK.union(OFlags::PATH), Mode::empty())?;
    let name = format!("/proc/self/fd/{}", dir.as_raw_fd());
    rustix::fs::chmod(name, Mode::RWXU)
}

#[cfg(test)]
mod tests;
