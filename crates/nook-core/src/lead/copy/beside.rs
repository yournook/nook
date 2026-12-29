//! What a lead writes beside its copies.
//!
//! The lead of a group works in the directory that has them. A `CLAUDE.md` or a `.claude/` there would
//! count for each later conversation, also after one that was cleared. So what is no copy is moved
//! into a [`Change`], as what changes in a copy is.

use std::ffi::{CStr, CString, OsStr};
use std::fs;
use std::ops::ControlFlow;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, Mode, openat, renameat, statat};
use rustix::io::Errno;

use super::kept::{self, Change, FILES, RECORD};
use super::{ASIDE, dirs, hidden, next_change};
use crate::Error;
use crate::delete::{NO_LINK, make_writable, names_in};
use crate::lead::key::LeadKey;
use crate::lead::record::Record;
use crate::paths::NookDir;
use crate::task_git::file_error;
use crate::worktree::is_gone;
use crate::worktree::walk::{Seen, walk};

/// Moves what is beside the copies of `lead` into a change of `conversation`, and returns that if there
/// was something. A copy is what the `record` knows, so each has to be in it.
///
/// Directories without a file stay, as they do in a copy, because Git knows none and Claude Code makes
/// some. What only its owner can move
/// gets another name there, and the `record` keeps a sentence about that.
///
/// # Errors
///
/// Fails if something could not be moved. The next call goes on with it.
pub(crate) fn take_beside(
    nook: &NookDir,
    lead: &LeadKey,
    record: &mut Record,
    conversation: u32,
) -> Result<Option<Change>, Error> {
    take_with(nook, lead, record, conversation, move_out)
}

/// Does what [`take_beside`] does, and `moves` what has a name in one directory into another one.
fn take_with(
    nook: &NookDir,
    lead: &LeadKey,
    record: &mut Record,
    conversation: u32,
    moves: impl Fn(&OwnedFd, &CStr, &OwnedFd) -> Result<(), Errno>,
) -> Result<Option<Change>, Error> {
    let copies = nook.lead_copies(lead);
    let changes = nook.lead_changes(lead, conversation);
    finish(&changes, record, conversation)?;
    let Some(from) = dirs::open(&copies)? else {
        return Ok(None);
    };
    let is_known = |name: &CStr| {
        let name = name.to_string_lossy();
        record.copies.keys().any(|it| it.as_str() == name)
            || record.aside.iter().any(|it| *it == name)
    };
    let mut names = names_in(&from).map_err(|error| file_error(&copies, &error.into()))?;
    names.retain(|name| !is_known(name) && !has_only_dirs(&from, name));
    if names.is_empty() {
        return Ok(None);
    }
    let number = next_change(nook, lead, record, conversation)?;
    let dir = changes.join(number.to_string());
    let to = dirs::open_below(&nook.lead(lead), &dir.join(FILES))?;
    let mut paths = Vec::new();
    for name in &names {
        match moves(&from, name, &to) {
            Ok(()) => {}
            // Such as a directory of another user. Else it would keep the lead from starting for good.
            Err(Errno::ACCESS | Errno::PERM) => {
                put_aside(nook, lead, record, (&from, name))?;
                continue;
            }
            Err(error) => return Err(not_moved(&copies, name, &dir, error)),
        }
        // As Git says it of a new directory in a copy.
        let end = if is_dir(&to, name) { "/" } else { "" };
        paths.push(name.to_string_lossy().into_owned() + end);
    }
    if is_empty_change(&dir) {
        return Ok(None);
    }
    paths.sort_unstable();
    write(&dir, number, paths, None).map(Some)
}

fn move_out(from: &OwnedFd, name: &CStr, to: &OwnedFd) -> Result<(), Errno> {
    let to_move = || renameat(from, name, to, name);
    to_move().or_else(|error| match make_writable(from, name) {
        Ok(()) => to_move(),
        Err(_) => Err(error),
    })
}

/// Gives `name`, which can only be renamed in the directory `from` of the copies, a name there under
/// which no program looks for it.
fn put_aside(
    nook: &NookDir,
    lead: &LeadKey,
    record: &mut Record,
    (from, name): (&OwnedFd, &CStr),
) -> Result<(), Error> {
    let copies = nook.lead_copies(lead);
    let failed = |error| not_moved(&copies, name, &copies, error);
    let aside = [name.to_bytes(), b".", ASIDE.as_bytes()].concat();
    let aside = CString::new(aside).expect("neither part has a zero byte");
    let free = dirs::free_name(from, &aside).map_err(failed)?;
    let at = |name: &CStr| copies.join(OsStr::from_bytes(name.to_bytes()));
    // Before it has the name, or the next daemon would take that for something new of the lead.
    let known = free.to_string_lossy();
    if !record.aside.iter().any(|it| *it == known) {
        record.aside.push(known.into_owned());
    }
    record.say(format!(
        "Nook could not move {} away from beside the copies, so it is in {}, and Git can find a \
         repository there.",
        at(name).display(),
        at(&free).display()
    ));
    record.write(&nook.lead_record(lead))?;
    renameat(from, name, from, &*free).map_err(failed)
}

/// Whether nothing was moved into the change in `dir`, which is deleted then.
fn is_empty_change(dir: &Path) -> bool {
    // This deletes no directory that has something in it.
    let is_empty = fs::remove_dir(dir.join(FILES)).is_ok();
    if is_empty {
        let _ = fs::remove_dir(dir);
    }
    is_empty
}

/// Whether `name` in `dir` is a directory, and no link to one.
fn is_dir(dir: &OwnedFd, name: &CStr) -> bool {
    let found = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW);
    found.is_ok_and(|it| FileType::from_raw_mode(it.st_mode).is_dir())
}

/// Whether `name` in `dir` is a directory with nothing but directories in it, however deep. What cannot
/// be looked at is something.
fn has_only_dirs(dir: &OwnedFd, name: &CStr) -> bool {
    let opened = openat(dir, name, NO_LINK, Mode::empty());
    opened.is_ok_and(|opened| {
        let mut look = |(), seen: Seen<'_>| match seen {
            Seen::Entry { parent, name } if is_dir(parent, name) => ControlFlow::Continue(Some(())),
            _ => ControlFlow::Break(()),
        };
        walk(&opened, (), &mut look).is_continue()
    })
}

/// Writes down what the changes are that a daemon was killed in before it did, or that could not be
/// moved to the end. Those of a copy are finished with the copy.
fn finish(changes: &Path, record: &Record, conversation: u32) -> Result<(), Error> {
    for number in kept::numbers(changes)? {
        let dir = changes.join(number.to_string());
        let is_of_copy = record.moving(conversation).any(|it| it == number);
        if is_of_copy
            || is_gone(&dir.join(RECORD)) != Ok(true)
            || is_gone(&dir.join(FILES)) != Ok(false)
            || is_empty_change(&dir)
        {
            continue;
        }
        let why = "Nook was interrupted while it moved this from beside the copies";
        write(&dir, number, Vec::new(), Some(why.to_owned()))?;
    }
    Ok(())
}

/// Notes what is in the change in `dir`, once Git finds no repository in it.
fn write(
    dir: &Path,
    number: u32,
    paths: Vec<String>,
    not_compared: Option<String>,
) -> Result<Change, Error> {
    let files = dir.join(FILES);
    let hidden = hidden::hide(&files)?;
    let change = Change {
        number,
        project: None,
        paths,
        not_compared,
        repositories: hidden.repositories,
        problems: hidden.problems,
        files,
    };
    change.write(dir)?;
    Ok(change)
}

fn not_moved(copies: &Path, name: &CStr, dir: &Path, error: Errno) -> Error {
    let what = format!(
        "what the lead wrote could not be kept: could not move {} to {}",
        copies.join(OsStr::from_bytes(name.to_bytes())).display(),
        dir.display()
    );
    Error::failed(what, error)
}

#[cfg(test)]
mod tests;
