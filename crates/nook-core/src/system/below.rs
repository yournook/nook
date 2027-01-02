//! The files below a directory, without ever going through a symbolic link.
//!
//! `remove_file("clone/dir/file")` deletes a file elsewhere if `dir` is a link, also if it became
//! one right after somebody has looked. So each part of a path is opened on its own, from the
//! directory before it.

use std::fs::File;
use std::io::{self, ErrorKind};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Component, Path, PathBuf};
use std::{ffi::OsStr, ffi::OsString};

use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawMode, fgetxattr, fgetxattr_query, flistxattr,
    flistxattr_query, fsetxattr, mkdirat, open, openat, readlinkat, renameat, statat, symlinkat,
    unlinkat,
};
use rustix::io::Errno;

#[derive(Debug)]
pub(crate) struct Below(OwnedFd);

/// What is at a path itself, also if that is a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) kind: FileType,
    pub(crate) size: u64,
    pub(crate) stamp: Stamp,
}

/// Another one says that the file may have changed.
pub(crate) type Stamp = [i64; 6];

impl Found {
    pub(crate) fn is_dir(&self) -> bool {
        self.kind == FileType::Directory
    }
}

/// The directory that has the file, and its name there.
type At<'p> = (OwnedFd, &'p OsStr);

impl Below {
    /// The way to `dir` itself can have links.
    pub(crate) fn new(dir: &Path) -> io::Result<Self> {
        Ok(Self(open(dir, flags(OFlags::DIRECTORY), Mode::empty())?))
    }

    /// `None` if something above it is not there, or is no directory.
    fn at<'p>(&self, path: &'p Path) -> io::Result<Option<At<'p>>> {
        let mut dir = self.0.try_clone()?;
        let mut names = names(path)?;
        let Some(name) = names.pop() else {
            return Err(strange(path));
        };
        for part in names {
            match openat(&dir, part, flags(OFlags::DIRECTORY), Mode::empty()) {
                Ok(next) => dir = next,
                // `LOOP` is a link.
                Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Some((dir, name)))
    }

    fn at_there<'p>(&self, path: &'p Path) -> io::Result<At<'p>> {
        self.at(path)?.ok_or_else(|| ErrorKind::NotFound.into())
    }

    /// `None` also if a link or a file is above it.
    pub(crate) fn find(&self, path: &Path) -> io::Result<Option<Found>> {
        let Some((dir, name)) = self.at(path)? else {
            return Ok(None);
        };
        let stat = match statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let size = number(stat.st_size);
        Ok(Some(Found {
            kind: FileType::from_raw_mode(stat.st_mode),
            size: size.cast_unsigned(),
            stamp: [
                number(stat.st_ino),
                size,
                number(stat.st_mtime),
                number(stat.st_mtime_nsec),
                number(stat.st_ctime),
                number(stat.st_ctime_nsec),
            ],
        }))
    }

    pub(crate) fn has_dir(&self, path: &Path) -> bool {
        self.find(path)
            .is_ok_and(|it| it.is_some_and(|it| it.is_dir()))
    }

    pub(crate) fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        let (dir, name) = self.at_there(path)?;
        let target = readlinkat(&dir, name, Vec::new())?;
        Ok(OsString::from_vec(target.into_bytes()).into())
    }

    /// Only for reading. A FIFO does not wait for a writer.
    pub(crate) fn open(&self, path: &Path) -> io::Result<File> {
        let (dir, name) = self.at_there(path)?;
        Ok(openat(&dir, name, flags(OFlags::NONBLOCK), Mode::empty())?.into())
    }

    /// Fails if there is something at the path.
    pub(crate) fn create(&self, path: &Path) -> io::Result<File> {
        let (dir, name) = self.at_there(path)?;
        let new = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL;
        Ok(openat(&dir, name, flags(new), Mode::RUSR | Mode::WUSR)?.into())
    }

    pub(crate) fn create_link(&self, path: &Path, target: &Path) -> io::Result<()> {
        let (dir, name) = self.at_there(path)?;
        Ok(symlinkat(target, &dir, name)?)
    }

    /// With everything above it. What is there already stays.
    pub(crate) fn create_dir(&self, path: &Path) -> io::Result<()> {
        let mut dir = self.0.try_clone()?;
        for part in names(path)? {
            match mkdirat(&dir, part, Mode::from_raw_mode(EVERYBODY)) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            dir = openat(&dir, part, flags(OFlags::DIRECTORY), Mode::empty())?;
        }
        Ok(())
    }

    /// In the same directory. What is at the path `to` is gone then.
    pub(crate) fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let ((dir, from), (to_dir, to)) = (self.at_there(from)?, self.at_there(to)?);
        Ok(renameat(&dir, from, &to_dir, to)?)
    }

    /// A file or a link, or nothing.
    pub(crate) fn remove(&self, path: &Path) -> io::Result<()> {
        self.unlink(path, AtFlags::empty())
    }

    /// Fails if it has something in it.
    pub(crate) fn remove_dir(&self, path: &Path) -> io::Result<()> {
        self.unlink(path, AtFlags::REMOVEDIR)
    }

    fn unlink(&self, path: &Path, flags: AtFlags) -> io::Result<()> {
        let Some((dir, name)) = self.at(path)? else {
            return Ok(());
        };
        match unlinkat(&dir, name, flags) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// What the `umask` leaves of it, as with `mkdir`.
const EVERYBODY: RawMode = 0o777;

/// The content, the permissions, and what else a person can have attached to the file, such as the
/// resource fork on macOS. The system refuses some of that, which stays away then.
pub(crate) fn copy(mut from: &File, mut to: &File) -> io::Result<()> {
    io::copy(&mut from, &mut to)?;
    if let Err(error) = copy_attributes(from, to) {
        tracing::debug!(%error, "could not copy the attributes of a file");
    }
    to.set_permissions(from.metadata()?.permissions())
}

fn copy_attributes(from: &File, to: &File) -> io::Result<()> {
    // The size is asked for and then needed, and somebody can add one in between.
    const MORE: usize = 1024;
    let mut names = vec![0; flistxattr_query(from)? + MORE];
    let read = flistxattr(from, &mut names[..])?;
    for name in names[..read]
        .split(|it| *it == 0)
        .filter(|it| !it.is_empty())
    {
        let mut value = vec![0; fgetxattr_query(from, name)?];
        let read = fgetxattr(from, name, &mut value[..])?;
        let set = fsetxattr(to, name, &value[..read], rustix::fs::XattrFlags::empty());
        if let Err(error) = set {
            tracing::debug!(%error, "could not copy an attribute of a file");
        }
    }
    Ok(())
}

fn flags(more: OFlags) -> OFlags {
    OFlags::NOFOLLOW | OFlags::CLOEXEC | more
}

/// Each system has other types for them.
fn number(it: impl TryInto<i64>) -> i64 {
    it.try_into().unwrap_or(i64::MAX)
}

/// Git has no other path in a commit, unless somebody has made it with something else.
fn names(path: &Path) -> io::Result<Vec<&OsStr>> {
    let names = path.components().map(|it| match it {
        Component::Normal(name) => Ok(name),
        _ => Err(strange(path)),
    });
    names.collect()
}

fn strange(path: &Path) -> io::Error {
    let why = format!("{} is not a path below a directory", path.display());
    io::Error::new(ErrorKind::InvalidInput, why)
}

#[cfg(test)]
mod tests;
