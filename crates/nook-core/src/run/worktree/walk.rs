//! Looking for a name below a directory that a task can change at any time.
//!
//! Each directory is opened from the one that has it, without following a link. How deep they are
//! costs neither open files nor the stack of the thread, see [`Descent`].

use std::ffi::{CStr, CString};
use std::os::fd::OwnedFd;

use rustix::fs::{Dir, FileType, Mode, openat};
use rustix::io::Errno;

use crate::system::delete::NO_LINK;
use crate::system::descent::Descent;

/// A directory that was met and not read yet, or something that can be one.
type Unread = (CString, FileType);

/// Whether anything below `dir` has this `name`.
///
/// # Errors
///
/// Fails if something there cannot be read, or is not there any more.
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
        let inside = match openat(way.here()?, &next, NO_LINK, Mode::empty()) {
            Ok(inside) => inside,
            Err(error) if is_no_directory(kind, error) => continue,
            Err(error) => return Err(error),
        };
        let Some(inner) = read(&inside, name)? else {
            return Ok(true);
        };
        way.enter(&next, inside)?;
        unread.push(inner);
    }
    Ok(false)
}

/// Whether the `error` of opening something as a directory only says that it is none. Not every
/// file system says what an entry is. If this one said that it is a directory, that is gone.
fn is_no_directory(kind: FileType, error: Errno) -> bool {
    kind == FileType::Unknown && [Errno::NOTDIR, Errno::LOOP].contains(&error)
}

/// What in `dir` can be a directory, or `None` if something in it has the name `wanted`.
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
