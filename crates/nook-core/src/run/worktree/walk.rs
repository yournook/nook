//! Looking for a name below a directory that a task can change at any time. Each directory is
//! opened from the one that has it, without following a link.

use std::ffi::{CStr, CString};
use std::os::fd::{AsFd, OwnedFd};

use rustix::fs::{Dir, FileType, Mode, openat};
use rustix::io::Errno;

use crate::system::delete::NO_LINK;
use crate::system::descent::Descent;

/// A directory that was not read yet, or an entry that can be one.
type Unread = (CString, FileType);

pub(crate) fn is_below(dir: &OwnedFd, name: &CStr) -> Result<bool, Errno> {
    let mut way = Descent::new(dir);
    let Some(first) = read(dir, name)? else {
        return Ok(true);
    };
    // Those of each directory on the way, from `dir` on.
    let mut unread = vec![first];
    while let Some(here) = unread.last_mut() {
        let Some((next, kind)) = here.pop() else {
            unread.pop();
            way.leave();
            continue;
        };
        let Some(inside) = open(way.here()?, &next, kind)? else {
            continue;
        };
        let Some(inner) = read(&inside, name)? else {
            return Ok(true);
        };
        way.enter(&next, inside)?;
        unread.push(inner);
    }
    Ok(false)
}

/// `None` if `name` is no directory. Not every file system says what an entry is.
fn open(dir: impl AsFd, name: &CStr, kind: FileType) -> Result<Option<OwnedFd>, Errno> {
    match openat(dir, name, NO_LINK, Mode::empty()) {
        Err(Errno::NOTDIR | Errno::LOOP) if kind == FileType::Unknown => Ok(None),
        opened => opened.map(Some),
    }
}

/// `None` if something in `dir` has the name `wanted`.
fn read(dir: &OwnedFd, wanted: &CStr) -> Result<Option<Vec<Unread>>, Errno> {
    let mut inner = Vec::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == wanted {
            return Ok(None);
        }
        let kind = entry.file_type();
        if ![c".", c".."].contains(&name) && matches!(kind, FileType::Directory | FileType::Unknown)
        {
            inner.push((name.to_owned(), kind));
        }
    }
    Ok(Some(inner))
}

#[cfg(test)]
mod tests;
