//! Directories that the lead could have replaced by a link to work of the person.
//!
//! Nook opens each of them from the one above it and follows no link, so that it never moves or
//! writes a file at the other end.

use std::ffi::{CStr, CString};
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{AtFlags, CWD, Mode, OFlags, mkdirat, openat, renameat, statat};
use rustix::io::Errno;

use crate::Error;
use crate::delete::{NO_LINK, make_writable, names_in};

/// Opens the directory `path`, or returns `None` if nothing is there.
///
/// # Errors
///
/// Fails if a link or something else is in its place.
pub(super) fn open(path: &Path) -> Result<Option<OwnedFd>, Error> {
    match openat(CWD, path, NO_LINK, Mode::empty()) {
        Ok(dir) => Ok(Some(dir)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(not_usable(path, error)),
    }
}

/// Like [`open`], but also fails if nothing is there.
pub(super) fn existing(path: &Path) -> Result<OwnedFd, Error> {
    open(path)?.ok_or_else(|| not_usable(path, Errno::NOENT))
}

/// Opens the directory `path`, which is below the directory `top`, and makes what is missing of it.
///
/// # Errors
///
/// Fails if a link or something else is in the place of one of them, except for `top`.
pub(super) fn open_below(top: &Path, path: &Path) -> Result<OwnedFd, Error> {
    let below = path.strip_prefix(top).expect("the caller names one below");
    openat(
        CWD,
        top,
        OFlags::DIRECTORY.union(OFlags::CLOEXEC),
        Mode::empty(),
    )
    .and_then(|top| enter(top, below))
    .map_err(|error| not_usable(path, error))
}

/// Goes from the directory `dir` on into `path`, and makes what is missing of it.
pub(super) fn enter(mut dir: OwnedFd, path: &Path) -> Result<OwnedFd, Errno> {
    for name in path {
        match mkdirat(&dir, name, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(error),
        }
        dir = openat(&dir, name, NO_LINK, Mode::empty())?;
    }
    Ok(dir)
}

fn not_usable(path: &Path, error: Errno) -> Error {
    let what = format!(
        "could not use {}, which must be a directory of Nook and not a link to another one",
        path.display()
    );
    Error::failed(what, error)
}

/// Moves everything that is directly in `from` to `to`. Nothing in `to` is replaced: if a name is
/// taken there, as after a move that was interrupted, the entry gets a number. A directory that the
/// user cannot change, which nobody can move, is opened for them.
///
/// # Errors
///
/// Fails at the first entry that cannot be moved, and names it. Those before it are in `to`.
pub(super) fn move_all(from: &OwnedFd, to: &OwnedFd) -> Result<(), (CString, Errno)> {
    let names = names_in(from).map_err(|error| (c".".to_owned(), error))?;
    for name in names {
        let to_move = || free_name(to, &name).and_then(|free| renameat(from, &*name, to, &*free));
        let mut moved = to_move();
        if moved.is_err() && make_writable(from, &*name).is_ok() {
            moved = to_move();
        }
        moved.map_err(|error| (name, error))?;
    }
    Ok(())
}

/// `name`, or `name` with the first number from 2 on with which it is free in `dir`.
pub(super) fn free_name(dir: &OwnedFd, name: &CStr) -> Result<CString, Errno> {
    let mut free = name.to_owned();
    for number in 2_u32.. {
        match statat(dir, &*free, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => break,
            Err(error) => return Err(error),
            Ok(_) => {
                let numbered = [name.to_bytes(), format!(".{number}").as_bytes()].concat();
                free = CString::new(numbered).expect("neither part has a zero byte");
            }
        }
    }
    Ok(free)
}

/// Whether nothing is in `dir`.
pub(super) fn is_empty(dir: &OwnedFd) -> Result<bool, Errno> {
    names_in(dir).map(|names| names.is_empty())
}
