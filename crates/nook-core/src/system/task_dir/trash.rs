//! What nook has moved out of a worktree, until it is deleted.
//!
//! nook decides whether something can be deleted when nobody can change it in the worktree any
//! more, and it can be killed before that. So the name of each thing in a [`Trash`] says whether it
//! is cleared, and nothing else is ever deleted. The rest moves to a [place](kept_beside) that nook
//! does not touch again, and the person is told of it.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, FileType, Mode, mkdirat, open, openat, renameat, statat};
use rustix::io::Errno;

use crate::Error;
use crate::system::delete::{Deletion, NO_LINK, make_writable, names_in};
use crate::system::private;

const TRASH: &str = ".nook-reclaimed";

/// What has this ending can be deleted.
const CLEARED: &str = ".cleared";

/// The ending of what has to stay and could not be moved away, so that the details of the task can
/// name it. Without it, somebody may still decide.
const STUCK: &str = ".stuck";

/// Takes output out of the worktree at once, to delete it later.
#[derive(Debug)]
pub(crate) struct Trash {
    parent: OwnedFd,
    name: CString,
    path: PathBuf,
    handle: OwnedFd,
    /// For what has to stay.
    kept: PathBuf,
    moved: usize,
}

impl Trash {
    /// In `parent`, the directory for the temporary files of the task, so that the trash goes with
    /// the task if nook is killed. What is cleared in an earlier one is deleted.
    ///
    /// The caller holds the [`ProjectLock`](crate::system::lock::ProjectLock) from here until it
    /// has decided about the last thing that it [takes](Self::take), so nobody else decides about
    /// it.
    pub(crate) fn new(parent: &Path) -> Result<Self, Error> {
        static MADE: AtomicU64 = AtomicU64::new(0);

        let failed = |error: Errno| {
            let what = format!("could not prepare a directory in {}", parent.display());
            Error::failed(what, io::Error::from(error))
        };
        let mut deletion = Deletion::default();
        settle_all(parent, &mut deletion).map_err(failed)?;
        fail_if_left(&deletion)?;
        let opened = open(parent, NO_LINK, Mode::empty()).map_err(failed)?;
        let name = loop {
            // An earlier daemon has counted from 0 too.
            let name = format!("{TRASH}-{}", MADE.fetch_add(1, Ordering::Relaxed));
            match mkdirat(&opened, &*name, Mode::RWXU) {
                Err(Errno::EXIST) => {}
                made => break made.map(|()| name).map_err(failed)?,
            }
        };
        Ok(Self {
            handle: openat(&opened, &*name, NO_LINK, Mode::empty()).map_err(failed)?,
            path: parent.join(&name),
            name: CString::new(name).expect("it has a number and no NUL"),
            parent: opened,
            kept: kept_beside(parent),
            moved: 0,
        })
    }

    /// True if nook was killed, or could not delete or move something.
    pub(crate) fn is_left(parent: &Path) -> bool {
        let opened = open(parent, NO_LINK, Mode::empty());
        opened
            .and_then(|parent| left_in(&parent))
            .is_ok_and(|left| !left.is_empty())
    }

    /// Returns the place in the trash. Until that is [cleared](Self::clear), what is there counts
    /// as needed.
    pub(crate) fn take(&mut self, from: &OwnedFd, name: &OsStr) -> Result<String, Errno> {
        let place = self.moved.to_string();
        let out = || renameat(from, name, &self.handle, &*place);
        // A read-only directory cannot get into another one.
        out().or_else(|_| make_writable(from, name).and_then(|()| out()))?;
        self.moved += 1;
        Ok(place)
    }

    pub(crate) fn open(&self, place: &str) -> Result<OwnedFd, Errno> {
        openat(&self.handle, place, NO_LINK, Mode::empty())
    }

    pub(crate) fn clear(&self, place: &str) -> Result<(), Errno> {
        let cleared = format!("{place}{CLEARED}");
        renameat(&self.handle, place, &self.handle, &*cleared)
    }

    /// If something has made a new `name` in `to` meanwhile, both stay, under different names.
    /// Returns the name of what came from `place`.
    pub(crate) fn give_back(
        &self,
        place: &str,
        to: &OwnedFd,
        name: &OsStr,
    ) -> Result<OsString, Errno> {
        let back = |name: OsString| renameat(&self.handle, place, to, &*name).map(|()| name);
        back(name.to_owned()).or_else(|_| {
            let mut other = name.to_owned();
            other.push(".nook-kept");
            back(other)
        })
    }

    /// Moves what is at `place` to where nook never deletes it, and returns where it is now. If
    /// that fails, it stays in the trash and is tried again.
    pub(crate) fn keep(&self, place: &str) -> PathBuf {
        let name = CString::new(place).expect("it is a number");
        keep(&self.handle, &name, &self.kept).unwrap_or_else(|error| {
            let is_named = mark_stuck(&self.handle, &name);
            let place = self.path.join(is_named.as_deref().unwrap_or(place));
            warn_of_stuck(&place, error);
            place
        })
    }

    /// Deletes only what is cleared, which can take some seconds. This needs no lock, because
    /// whoever has it is the only one to move the rest.
    pub(crate) fn delete(self) -> Result<(), Error> {
        let mut deletion = Deletion::default();
        let failed = |error: Errno| {
            let what = format!("could not delete {}", self.path.display());
            Error::failed(what, io::Error::from(error))
        };
        let stay = |_: &OwnedFd, _: &CStr| Ok(false);
        empty(&self.parent, &self.name, &self.path, stay, &mut deletion).map_err(failed)?;
        fail_if_left(&deletion)
    }
}

fn fail_if_left(deletion: &Deletion) -> Result<(), Error> {
    deletion.left().map_or(Ok(()), |left| {
        Err(Error::other(format!("could not delete {left}")))
    })
}

fn warn_of_stuck(path: &Path, error: Errno) {
    tracing::warn!(
        %error,
        "nook could not move {} to where it stays, and it does not delete it",
        path.display()
    );
}

/// What nook does not delete goes here, each under a number. This is next to `own`, the directory
/// for the temporary files of the task, so it is on the same disk and nothing deletes it with the
/// task.
fn kept_beside(own: &Path) -> PathBuf {
    own.with_added_extension("kept")
}

/// What is [kept beside](kept_beside) `own` and still there. If nobody can tell, it is the whole
/// directory.
pub(super) fn all_kept(own: &Path) -> Vec<PathBuf> {
    let kept = kept_beside(own);
    let entries = match fs::read_dir(&kept) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        entries => entries,
    };
    let names = entries.and_then(|entries| {
        let names = entries.map(|entry| Ok(entry?.file_name()));
        names.collect::<io::Result<Vec<_>>>()
    });
    let Ok(names) = names else {
        return vec![kept];
    };
    // The Finder of macOS leaves a file of its own in each directory that somebody opens.
    let numbers = names.iter().filter_map(|name| name.to_str()?.parse().ok());
    let mut numbers: Vec<u64> = numbers.collect();
    numbers.sort_unstable();
    let numbers = numbers.iter();
    numbers
        .map(|number| kept.join(number.to_string()))
        .collect()
}

/// Deletes what is cleared in every [`Trash`] in `parent`, and moves the rest to where it stays.
/// Returns the names of those with something that cannot be deleted, with the reasons.
///
/// The caller holds the [`ProjectLock`](crate::system::lock::ProjectLock), so nobody still decides
/// about something.
pub(super) fn settle_all(
    parent: &Path,
    deletion: &mut Deletion,
) -> Result<Vec<(CString, Errno)>, Errno> {
    let kept = kept_beside(parent);
    let opened = open(parent, NO_LINK, Mode::empty())?;
    let mut stuck = Vec::new();
    for name in left_in(&opened)? {
        let path = parent.join(OsStr::from_bytes(name.to_bytes()));
        let away = |trash: &OwnedFd, entry: &CStr| {
            let moved = keep(trash, entry, &kept).map(|_| true);
            moved.inspect_err(|_| {
                mark_stuck(trash, entry);
            })
        };
        if let Err(error) = empty(&opened, &name, &path, away, deletion) {
            warn_of_stuck(&path, error);
            stuck.push((name, error));
        }
    }
    Ok(stuck)
}

/// Deletes what is cleared in the [`Trash`] at `path`, which is `name` in `parent`, and the trash
/// itself if nothing stays in it. `move_away` says whether it moved something of the rest. Fails
/// with the first error, after everything was tried.
fn empty(
    parent: &OwnedFd,
    name: &CStr,
    path: &Path,
    move_away: impl Fn(&OwnedFd, &CStr) -> Result<bool, Errno>,
    deletion: &mut Deletion,
) -> Result<(), Errno> {
    let opened = make_writable(parent, name)
        .and_then(|()| openat(parent, name, NO_LINK, Mode::empty()))
        .and_then(|trash| Ok((names_in(&trash)?, trash)));
    let (entries, trash) = match opened {
        // Whoever made it has just deleted it.
        Err(Errno::NOENT) => return Ok(()),
        opened => opened?,
    };
    let mut are_away = Ok(true);
    for entry in entries {
        if entry.to_bytes().ends_with(CLEARED.as_bytes()) {
            let path = path.join(OsStr::from_bytes(entry.to_bytes()));
            deletion.remove(&trash, &*entry, &path);
        } else {
            let is_away = move_away(&trash, &entry);
            are_away = are_away.and_then(|before| Ok(is_away? && before));
        }
    }
    if are_away? && deletion.left().is_none() {
        deletion.remove(parent, name, path);
    }
    Ok(())
}

/// Returns where it is now, under a free number in `kept`.
fn keep(from: &OwnedFd, name: &CStr, kept: &Path) -> Result<PathBuf, Errno> {
    private::create_dir(kept).map_err(|error| Errno::from_io_error(&error).unwrap_or(Errno::IO))?;
    let opened = open(kept, NO_LINK, Mode::empty())?;
    // A read-only directory cannot get into another one.
    let _ = make_writable(from, name);
    let is_free = |number: &String| statat(&opened, &**number, AtFlags::SYMLINK_NOFOLLOW).is_err();
    let mut numbers = (1_u64..).map(|number| number.to_string());
    let number = numbers.find(is_free).expect("there is always another one");
    renameat(from, name, &opened, &*number)?;
    let place = kept.join(number);
    tracing::warn!(
        "nook does not delete {}, which it has moved out of a worktree, because it cannot tell \
         whether somebody needs it; move what you need to another place, and delete the rest",
        place.display()
    );
    Ok(place)
}

/// Returns the new name. A full disk does not prevent this. If something else does, the closing of
/// the task still names the trash.
fn mark_stuck(trash: &OwnedFd, name: &CStr) -> Option<String> {
    let name = name.to_str().ok()?;
    if name.ends_with(STUCK) {
        return Some(name.to_owned());
    }
    let marked = format!("{name}{STUCK}");
    renameat(trash, name, trash, &*marked).ok()?;
    Some(marked)
}

/// What is [marked](mark_stuck) in every [`Trash`] in `parent`. When the task closes, nook says
/// what it cannot read.
pub(super) fn all_stuck(parent: &Path) -> Vec<PathBuf> {
    let opened = open(parent, NO_LINK, Mode::empty());
    let Ok((opened, left)) = opened.and_then(|it| left_in(&it).map(|left| (it, left))) else {
        return Vec::new();
    };
    let mut stuck = Vec::new();
    for trash in left {
        let inside = openat(&opened, &*trash, NO_LINK, Mode::empty());
        let entries = inside.and_then(|inside| names_in(&inside));
        let entries = entries.unwrap_or_default().into_iter();
        let marked = entries.filter(|name| name.to_bytes().ends_with(STUCK.as_bytes()));
        let trash = parent.join(OsStr::from_bytes(trash.to_bytes()));
        stuck.extend(marked.map(|name| trash.join(OsStr::from_bytes(name.to_bytes()))));
    }
    stuck.sort_unstable();
    stuck
}

/// Leaves out what a program of the task has made with such a name, such as a link to a directory
/// of the user.
fn left_in(parent: &OwnedFd) -> Result<Vec<CString>, Errno> {
    let mut names = names_in(parent)?;
    names.retain(|name| {
        // What cannot be looked up can be one.
        let is_other = || {
            let found = statat(parent, &**name, AtFlags::SYMLINK_NOFOLLOW);
            found.is_ok_and(|it| FileType::from_raw_mode(it.st_mode) != FileType::Directory)
        };
        name.to_bytes().starts_with(TRASH.as_bytes()) && !is_other()
    });
    Ok(names)
}

#[cfg(test)]
mod tests;
