//! Going through everything below a directory that a task can change at any time.
//!
//! Each directory is opened from the one that has it, without following a link. How deep they are
//! costs neither open files nor the stack of the thread, see [`Descent`].

use std::ffi::{CStr, CString};
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;

use rustix::fs::{Dir, FileType, Mode, openat};
use rustix::io::Errno;

use crate::delete::NO_LINK;
use crate::descent::Descent;

/// What is met on the way.
pub(super) enum Seen<'a> {
    /// The entry `name` of the directory `parent`.
    Entry { parent: &'a OwnedFd, name: &'a CStr },
    /// Something in the directory cannot be read, or it is not there any more, so that nobody knows
    /// what became of what it has.
    Failed(Errno),
}

/// A directory that was met and not read yet, or something that can be one.
struct Unread<T> {
    name: CString,
    kind: FileType,
    /// What `look` has returned for it.
    of: T,
}

/// Goes through everything below `dir`. `look` gets what is met, with what it has returned for the
/// directory that has it, or `of` for `dir` itself. A directory for which it returns `None` is left
/// out. If it breaks, this ends.
pub(super) fn walk<T: Copy>(
    dir: &OwnedFd,
    of: T,
    look: &mut impl FnMut(T, Seen<'_>) -> ControlFlow<(), Option<T>>,
) -> ControlFlow<()> {
    let mut way = Descent::new(dir);
    // Those of each directory on the way, from `dir` on.
    let mut unread = vec![read(dir, of, look)?];
    while let Some(here) = unread.last_mut() {
        let Some(Unread { name, kind, of }) = here.pop() else {
            unread.pop();
            way.leave();
            continue;
        };
        let opened = way.here().map_err(|error| (error, false)).and_then(|here| {
            openat(here, &name, NO_LINK, Mode::empty())
                .map_err(|error| (error, is_no_directory(kind, error)))
        });
        match opened {
            Ok(inside) => {
                let inner = read(&inside, of, look)?;
                match way.enter(&name, inside) {
                    Ok(()) => unread.push(inner),
                    Err(error) => {
                        look(of, Seen::Failed(error))?;
                    }
                }
            }
            Err((_, true)) => {}
            Err((error, false)) => {
                look(of, Seen::Failed(error))?;
            }
        }
    }
    ControlFlow::Continue(())
}

/// Whether the `error` of opening something as a directory only says that it is none. Not every
/// file system says what an entry is. If this one said that it is a directory, that is gone.
fn is_no_directory(kind: FileType, error: Errno) -> bool {
    kind == FileType::Unknown && [Errno::NOTDIR, Errno::LOOP].contains(&error)
}

/// Shows `look` what is in `dir`, and returns what can be a directory of that.
fn read<T: Copy>(
    dir: &OwnedFd,
    of: T,
    look: &mut impl FnMut(T, Seen<'_>) -> ControlFlow<(), Option<T>>,
) -> ControlFlow<(), Vec<Unread<T>>> {
    let mut inner = Vec::new();
    let entries = match Dir::read_from(dir) {
        Ok(entries) => entries,
        Err(error) => {
            look(of, Seen::Failed(error))?;
            return ControlFlow::Continue(inner);
        }
    };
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
        let kind = entry.file_type();
        if matches!(kind, FileType::Directory | FileType::Unknown) {
            inner.extend(below.map(|of| Unread {
                name: name.to_owned(),
                kind,
                of,
            }));
        }
    }
    ControlFlow::Continue(inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_may_be_no_directory_is_left_out_if_it_is_none() {
        for (kind, error, is_none) in [
            (FileType::Unknown, Errno::NOTDIR, true),
            (FileType::Unknown, Errno::LOOP, true),
            (FileType::Unknown, Errno::ACCESS, false),
            (FileType::Directory, Errno::NOTDIR, false),
            (FileType::Directory, Errno::LOOP, false),
        ] {
            assert_eq!(is_no_directory(kind, error), is_none, "{kind:?} {error}");
        }
    }
}
