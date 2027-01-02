//! Files below a directory, reached without following a link.
//!
//! Each directory on the way is opened from the one that has it. So what somebody puts in the place
//! of one of them, also at this moment, leads nowhere else.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{
    AtFlags, CWD, FileType, Mode, OFlags, XattrFlags, fgetxattr, fgetxattr_query, flistxattr,
    flistxattr_query, fsetxattr, mkdirat, openat, readlinkat, renameat, statat, symlinkat,
    unlinkat,
};
use rustix::io::Errno;

use crate::system::delete::NO_LINK;

#[derive(Debug)]
pub(crate) struct Below(OwnedFd);

/// A name in a directory, whether or not something has it.
#[derive(Debug)]
pub(crate) struct Spot<'a> {
    dir: OwnedFd,
    name: &'a OsStr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
    Other,
}

impl Below {
    pub(crate) fn open(top: &Path) -> io::Result<Self> {
        Ok(Self(openat(CWD, top, NO_LINK, Mode::empty())?))
    }

    /// `None` if a directory on the way is missing, or if something else has its name.
    pub(crate) fn find<'p>(&self, path: &'p Path) -> io::Result<Option<Spot<'p>>> {
        match self.spot(path, |_, _| Ok(())) {
            Ok(spot) => Ok(Some(spot)),
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Makes the directories on the way that are missing.
    pub(crate) fn make_way<'p>(&self, path: &'p Path) -> io::Result<Spot<'p>> {
        let make = |dir: &OwnedFd, name: &OsStr| match mkdirat(dir, name, Mode::from(0o777)) {
            Err(Errno::EXIST) => Ok(()),
            made => made,
        };
        Ok(self.spot(path, make)?)
    }

    fn spot<'p>(
        &self,
        path: &'p Path,
        before: impl Fn(&OwnedFd, &OsStr) -> Result<(), Errno>,
    ) -> Result<Spot<'p>, Errno> {
        let mut names = path.components().map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(Errno::INVAL),
        });
        let name = names.next_back().ok_or(Errno::INVAL)??;
        let mut dir = openat(&self.0, ".", NO_LINK, Mode::empty())?;
        for name in names {
            let name = name?;
            before(&dir, name)?;
            dir = openat(&dir, name, NO_LINK, Mode::empty())?;
        }
        Ok(Spot { dir, name })
    }
}

impl Spot<'_> {
    /// `None` if nothing is there.
    pub(crate) fn kind(&self) -> io::Result<Option<Kind>> {
        let found = match statat(&self.dir, self.name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(found) => found,
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        Ok(Some(match FileType::from_raw_mode(found.st_mode) {
            FileType::RegularFile => Kind::File,
            FileType::Directory => Kind::Dir,
            FileType::Symlink => Kind::Link,
            _ => Kind::Other,
        }))
    }

    /// To read it. Fails if a link is there.
    pub(crate) fn open(&self) -> io::Result<File> {
        // Opening a FIFO would wait for a writer.
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        Ok(openat(&self.dir, self.name, flags, Mode::empty())?.into())
    }

    pub(crate) fn target(&self) -> io::Result<PathBuf> {
        let target = readlinkat(&self.dir, self.name, Vec::new())?;
        Ok(OsString::from_vec(target.into_bytes()).into())
    }

    /// Something that is not there is removed already.
    pub(crate) fn remove(&self) -> io::Result<()> {
        unless_missing(unlinkat(&self.dir, self.name, AtFlags::empty()))
    }

    /// Fails if something is in it.
    pub(crate) fn remove_dir(&self) -> io::Result<()> {
        unless_missing(unlinkat(&self.dir, self.name, AtFlags::REMOVEDIR))
    }

    pub(crate) fn make_dir(&self) -> io::Result<()> {
        Ok(mkdirat(&self.dir, self.name, Mode::from(0o777))?)
    }

    /// The name `beside` in the same directory.
    pub(crate) fn beside<'n>(&self, beside: &'n OsStr) -> io::Result<Spot<'n>> {
        Ok(Spot {
            dir: self.dir.try_clone()?,
            name: beside,
        })
    }

    /// Fails if something is there.
    pub(crate) fn copy_from(&self, from: &File) -> io::Result<()> {
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
        let to = openat(&self.dir, self.name, flags, Mode::RUSR | Mode::WUSR)?;
        copy(from, &to.into())
    }

    /// Fails if something is there.
    pub(crate) fn link_to(&self, target: &Path) -> io::Result<()> {
        Ok(symlinkat(target, &self.dir, self.name)?)
    }

    /// Takes the place of what `to` has, unless that is a directory.
    pub(crate) fn rename(&self, to: &Spot<'_>) -> io::Result<()> {
        Ok(renameat(&self.dir, self.name, &to.dir, to.name)?)
    }
}

/// With the mode, and with the extended attributes that the other disk takes. On macOS, a resource
/// fork is one of them.
pub(crate) fn copy(from: &File, to: &File) -> io::Result<()> {
    io::copy(&mut &*from, &mut &*to)?;
    if let Err(error) = copy_attributes(from, to) {
        tracing::debug!(%error, "could not copy the extended attributes of a file");
    }
    to.set_permissions(from.metadata()?.permissions())
}

fn copy_attributes(from: &File, to: &File) -> Result<(), Errno> {
    let mut names = vec![0; flistxattr_query(from)?];
    let length = flistxattr(from, &mut names[..])?;
    names.truncate(length);
    for name in names.split(|byte| *byte == 0).filter(|it| !it.is_empty()) {
        let mut value = vec![0; fgetxattr_query(from, name)?];
        let length = fgetxattr(from, name, &mut value[..])?;
        // Some are only for the system to set.
        let _ = fsetxattr(to, name, &value[..length], XattrFlags::empty());
    }
    Ok(())
}

fn unless_missing(removed: Result<(), Errno>) -> io::Result<()> {
    match removed {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
