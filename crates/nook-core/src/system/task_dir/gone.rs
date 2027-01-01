//! The worktrees of closed tasks, until they are deleted, which can take seconds.
//!
//! Nobody should wait for that, so a worktree moves to `<task>.gone/<number>`, next to the
//! directory for the temporary files of the task. Only what Git has forgotten and nobody can need
//! any more gets there, so it is deleted without the lock and without a look at the task, also by
//! the next daemon.

use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, Mode, openat};

use super::is_dir;
use crate::system::delete::{Deletion, NO_LINK, names_in};
use crate::system::paths::NookDir;
use crate::system::private;
use nook_protocol::project::ProjectName;
use nook_protocol::task::TaskId;

const GONE: &str = "gone";

/// Takes the worktree that [`take_in`](super::take_in) has `moved`, for [`delete_all`]. False for
/// one with something that nook may be unable to delete, because whoever closes the task has to be
/// told of that.
///
/// The caller holds the [`ProjectLock`](crate::system::lock::ProjectLock) of the project.
pub(crate) fn take(nook: &NookDir, project: &ProjectName, id: TaskId, moved: &Path) -> bool {
    let gone = nook.task_tmp(project, id).with_added_extension(GONE);
    let take = || -> io::Result<bool> {
        if !can_be_deleted(moved)? {
            return Ok(false);
        }
        private::create_dir(&gone)?;
        let is_free = |place: &PathBuf| fs::symlink_metadata(place).is_err();
        let mut places = (1..).map(|number: u64| gone.join(number.to_string()));
        let place = places.find(is_free).expect("there is always another one");
        fs::rename(moved, place)?;
        Ok(true)
    };
    take().unwrap_or_else(|error| {
        tracing::warn!(%error, "deleting {} at once", moved.display());
        false
    })
}

/// No link is followed.
fn can_be_deleted(dir: &Path) -> io::Result<bool> {
    let own = rustix::process::geteuid().as_raw();
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let found = entry.metadata()?;
            // A container can have made it as another user.
            if is_locked(&found) || (found.is_dir() && found.uid() != own) {
                return Ok(false);
            }
            if found.is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    Ok(true)
}

#[cfg(not(target_os = "linux"))]
fn is_locked(found: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;

    // UF_IMMUTABLE and UF_APPEND, and the same of the system with SF_NOUNLINK.
    const LOCKS: u32 = 0x16_0006;
    found.st_flags() & LOCKS != 0
}

#[cfg(target_os = "linux")]
fn is_locked(_: &fs::Metadata) -> bool {
    false
}

/// What cannot be deleted stays for the next time, and the log names it. Only one caller at a time
/// may do this.
pub(crate) fn delete_all(nook: &NookDir, project: &ProjectName) {
    let entries = fs::read_dir(nook.tmp().join(project.as_str()));
    for gone in entries.into_iter().flatten().flatten() {
        let gone = gone.path();
        let whose = gone.file_stem().and_then(|name| name.to_str());
        let is_of_task = whose.is_some_and(|name| name.parse::<TaskId>().is_ok());
        if !is_of_task || gone.extension().is_none_or(|it| it != GONE) || !is_dir(&gone) {
            continue;
        }
        let mut deletion = Deletion::default();
        let opened = openat(CWD, &gone, NO_LINK, Mode::empty());
        match opened.and_then(|opened| Ok((names_in(&opened)?, opened))) {
            Ok((names, opened)) => {
                for name in names {
                    let path = gone.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
                    deletion.remove(&opened, &*name, &path);
                }
            }
            Err(error) => deletion.keep(&gone, error),
        }
        if let Some(left) = deletion.left() {
            tracing::warn!(%project, left, "could not delete all of a worktree that is gone");
        }
        let _ = fs::remove_dir(&gone);
    }
}

#[cfg(test)]
mod tests;
