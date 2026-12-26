//! Going through everything below a directory that a task can change at any time.
//!
//! Each directory is opened from the one that has it, without following a link.

use std::ffi::CStr;
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;

use rustix::fs::{Dir, FileType, Mode, openat};
use rustix::io::Errno;

use crate::delete::NO_LINK;

/// What is met on the way.
pub(super) enum Seen<'a> {
    /// The entry `name` of the directory `parent`.
    Entry { parent: &'a OwnedFd, name: &'a CStr },
    /// Something in the directory cannot be read, or the directory is too deep.
    Failed(Errno),
}

/// Goes through everything below `dir`, at most `left` directories deep. `look` gets what is met,
/// with what it has returned for the directory that has it, or `of` for `dir` itself. A directory
/// for which it returns `None` is left out. If it breaks, this ends.
///
/// Each directory on the way down stays open.
pub(super) fn walk<T: Copy>(
    dir: &OwnedFd,
    of: T,
    left: usize,
    look: &mut impl FnMut(T, Seen<'_>) -> ControlFlow<(), Option<T>>,
) -> ControlFlow<()> {
    let entries = match Dir::read_from(dir) {
        Ok(entries) => entries,
        Err(error) => return look(of, Seen::Failed(error)).map_continue(drop),
    };
    let mut inner = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                look(of, Seen::Failed(error))?;
                break;
            }
        };
        let name = entry.file_name();
        if [c".", c".."].contains(&name) {
            continue;
        }
        let below = look(of, Seen::Entry { parent: dir, name })?;
        // Not every file system says what an entry is.
        if matches!(entry.file_type(), FileType::Directory | FileType::Unknown) {
            inner.extend(below.map(|below| (name.to_owned(), below)));
        }
    }
    for (name, below) in inner {
        let opened = if left == 0 {
            Err(Errno::MFILE)
        } else {
            openat(dir, &name, NO_LINK, Mode::empty())
        };
        match opened {
            Ok(inside) => walk(&inside, below, left - 1, look)?,
            // It is no directory, or it is gone.
            Err(Errno::NOTDIR | Errno::LOOP | Errno::NOENT) => {}
            Err(error) => {
                look(below, Seen::Failed(error))?;
            }
        }
    }
    ControlFlow::Continue(())
}
