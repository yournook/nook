//! The worktrees of closed tasks, until they are deleted.
//!
//! That can take seconds, for which neither the one who closes a task should wait nor whoever needs
//! the project lock. So a worktree moves to `<task>.gone/<number>`, next to the directory for the
//! temporary files of the task, where a later run of the task does not meet it.
//!
//! Only what Git has forgotten and nobody can need any more gets there. So it is deleted without the
//! lock and without a look at the task, also by the next daemon.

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

/// How the name of a directory with such worktrees ends.
const GONE: &str = "gone";

/// Takes the worktree of the task `id` that [`take_in`](super::take_in) has `moved`, for [`delete_all`].
/// Returns whether it did. It leaves one that has something that Nook may be unable to delete,
/// because whoever closes the task has to be told of that.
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

/// Whether nothing in `dir` is known to stay if this user deletes it. No link is followed.
fn can_be_deleted(dir: &Path) -> io::Result<bool> {
    let own = rustix::process::geteuid().as_raw();
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let found = entry.metadata()?;
            // Such as what a container made as another user.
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

/// Whether the file has a flag of macOS, such as `uchg`, that keeps it from being deleted.
#[cfg(not(target_os = "linux"))]
fn is_locked(found: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt as _;

    // UF_IMMUTABLE and UF_APPEND, and the same of the system with SF_NOUNLINK.
    const LOCKS: u32 = 0x2 | 0x4 | 0x2_0000 | 0x4_0000 | 0x10_0000;
    found.st_flags() & LOCKS != 0
}

#[cfg(target_os = "linux")]
fn is_locked(_: &fs::Metadata) -> bool {
    false
}

/// Deletes every worktree of `project` that was [taken](take). What cannot be deleted stays for the
/// next time, and the log names it. Only one caller at a time may do this.
pub(crate) fn delete_all(nook: &NookDir, project: &ProjectName) {
    // There is none before the first task.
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
        // Not if something is left, or if another one was taken meanwhile.
        let _ = fs::remove_dir(&gone);
    }
}

#[cfg(test)]
mod tests;
