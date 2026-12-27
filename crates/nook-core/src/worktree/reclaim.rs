//! Taking build output out of the worktree of a task that is over, before the worktree goes.
//!
//! The agent, a process that it left, and the user can change the worktree at any time. So a
//! directory is looked up without following a link, is moved out by its handle, and goes back if
//! Git then sees any difference. Only what was moved out is deleted.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{AtFlags, Dir, FileType, Mode, open, openat, renameat, statat};
use rustix::io::Errno;

use crate::Error;
use crate::delete::{NO_LINK, make_writable, remove_all};
use crate::git::STATUS;
use crate::prepared::normalized;
use crate::task_git::TaskGit;

/// How the name of each [`Trash`] begins.
const TRASH: &str = ".nook-reclaimed";

/// A directory with nothing but output that Git ignores.
#[derive(Debug)]
pub(crate) struct Output<'a> {
    git: &'a TaskGit,
    /// The directory that has it.
    parent: OwnedFd,
    name: OsString,
    /// What Git said about the worktree when this was looked up.
    status: Vec<String>,
}

/// Where output is moved to, so that it is out of the worktree at once and deleted later.
#[derive(Debug)]
pub(crate) struct Trash {
    dir: PathBuf,
    handle: OwnedFd,
    moved: usize,
}

impl<'a> Output<'a> {
    /// Looks up `dir` in the worktree of `git`. Returns `None` if there is no such directory or if it has
    /// to stay: it is or is in a link, it has a file that Git tracks or does not ignore, it is
    /// of another repository or has one anywhere below it, or it has to do with one of the paths
    /// `kept`, which Nook put there and which nothing makes again.
    ///
    /// # Errors
    ///
    /// Fails if the worktree cannot be read or git fails.
    pub(crate) fn find(
        git: &'a TaskGit,
        dir: &Path,
        kept: &[PathBuf],
    ) -> Result<Option<Self>, Error> {
        let dir = &*normalized(dir);
        let is_kept = |path: &PathBuf| path.starts_with(dir) || dir.starts_with(path);
        if kept.iter().any(is_kept) {
            return Ok(None);
        }
        let failed = |error: Errno| {
            let what = format!("could not look up {} in the worktree", dir.display());
            Error::failed(what, io::Error::from(error))
        };
        let looked_up = look_up(git.worktree(), dir).map_err(failed)?;
        let Some((parent, name, inside)) = looked_up else {
            return Ok(None);
        };
        // The entries of `nook.toml` are paths and no patterns.
        let list = ["--literal-pathspecs", "ls-files", "-z", "--cached"];
        let list = git.git_with_its_index(&list);
        let list = list.args(["--others", "--exclude-standard", "--"]);
        if !list.args([dir]).entries()?.is_empty() {
            return Ok(None);
        }
        let status = status(git)?;
        // Last, because it takes the longest, and somebody could make one meanwhile. What
        // cannot be searched has to stay too.
        if has_repository(&inside).unwrap_or(true) {
            tracing::debug!("kept {}, which can have a repository", dir.display());
            return Ok(None);
        }
        Ok(Some(Self {
            git,
            parent,
            name,
            status,
        }))
    }

    /// Moves the directory to `trash`. Returns whether it is there. If Git sees a difference,
    /// something in it was not ignored or is tracked by now, and it goes back.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be moved, or if git fails. It is in the worktree then.
    pub(crate) fn move_to(self, trash: &mut Trash) -> Result<bool, Error> {
        let Self {
            git,
            parent,
            name,
            status: before,
        } = self;
        let failed = |error: Errno| {
            let what = format!("could not move {} out of the worktree", name.display());
            Error::failed(what, io::Error::from(error))
        };
        let moved = trash.moved.to_string();
        let out = || renameat(&parent, &name, &trash.handle, &moved);
        // A read-only directory cannot get into another one.
        out()
            .or_else(|_| make_writable(&parent, &name).and_then(|()| out()))
            .map_err(failed)?;
        trash.moved += 1;
        let after = status(git);
        if after.as_ref().is_ok_and(|after| *after == before) {
            return Ok(true);
        }
        let back = |name: &OsString| renameat(&trash.handle, &moved, &parent, name);
        // Something can have made a new one meanwhile. Then both stay.
        back(&name)
            .or_else(|_| {
                let mut other = name.clone();
                other.push(".nook-kept");
                back(&other)
            })
            .map_err(failed)?;
        after.map(|_| false)
    }
}

/// What Git says about the worktree of `git`, without what differs inside a submodule. Git would
/// run in there with its settings, which an agent can write, and which can name programs. No
/// output is taken out of a submodule, so nothing in there is at stake.
fn status(git: &TaskGit) -> Result<Vec<String>, Error> {
    let status = git.git_with_its_index(&STATUS);
    status.args(["--ignore-submodules=dirty"]).entries()
}

/// The directory that has `dir`, the name of `dir` in it, and `dir`, both opened. `None` if a
/// part of the path is missing, is no directory but for example a link, or is a repository of its
/// own.
fn look_up(worktree: &Path, dir: &Path) -> Result<Option<(OwnedFd, OsString, OwnedFd)>, Errno> {
    let mut found = None;
    let mut parent = open(worktree, NO_LINK, Mode::empty())?;
    for name in dir {
        if let Some((_, inside)) = found.take() {
            parent = inside;
        }
        // Where the case of a name does not matter, Git would not find the files of `SRC`.
        let mut entries = Dir::read_from(&parent)?.filter_map(Result::ok);
        let entry = entries.find(|entry| entry.file_name().to_bytes() == name.as_bytes());
        let Some(entry) = entry else {
            return Ok(None);
        };
        let inside = match openat(&parent, entry.file_name(), NO_LINK, Mode::empty()) {
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
            opened => opened?,
        };
        if statat(&inside, ".git", AtFlags::SYMLINK_NOFOLLOW).is_ok() {
            return Ok(None);
        }
        found = Some((name.to_owned(), inside));
    }
    Ok(found.map(|(name, inside)| (parent, name, inside)))
}

/// Whether a `.git` is anywhere below `dir`: the directory of a repository, or the file of a
/// worktree or a submodule. Git says nothing about a repository in a directory that it ignores,
/// and its commits may be nowhere else. No link is followed.
fn has_repository(dir: &OwnedFd) -> Result<bool, Errno> {
    let mut inner = Vec::new();
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == c".git" {
            return Ok(true);
        }
        // Not every file system says what an entry is.
        let may_be_dir = matches!(entry.file_type(), FileType::Directory | FileType::Unknown);
        if may_be_dir && ![c".", c".."].contains(&name) {
            inner.push(name.to_owned());
        }
    }
    for name in inner {
        let inside = match openat(dir, &name, NO_LINK, Mode::empty()) {
            // It is no directory, or it is gone.
            Err(Errno::NOTDIR | Errno::LOOP | Errno::NOENT) => continue,
            opened => opened?,
        };
        if has_repository(&inside)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Trash {
    /// Makes an empty one in `parent`, the directory for the temporary files of the task, so
    /// that it goes with the task if Nook is killed. What is there from an earlier one is
    /// deleted. That one may still be deleting it, so each has a name of its own.
    ///
    /// The caller holds the [`ProjectLock`](crate::lock::ProjectLock) from here until the last
    /// [`Output::move_to`], so nothing is still on its way to or from an earlier one.
    pub(crate) fn new(parent: &Path) -> Result<Self, Error> {
        static MADE: AtomicU64 = AtomicU64::new(0);

        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{TRASH}-{number}"));
        let made = left_in(parent)
            .and_then(|left| left.iter().try_for_each(|left| remove_all(left)))
            .and_then(|()| fs::create_dir(&dir))
            .and_then(|()| Ok(open(&dir, NO_LINK, Mode::empty())?));
        match made {
            Ok(handle) => Ok(Self {
                dir,
                handle,
                moved: 0,
            }),
            Err(error) => Err(Error::failed(
                format!("could not prepare {}", dir.display()),
                error,
            )),
        }
    }

    /// Whether `parent` has something from an earlier one, because Nook was killed or could not
    /// delete it.
    pub(crate) fn is_left(parent: &Path) -> bool {
        left_in(parent).is_ok_and(|left| !left.is_empty())
    }

    /// Deletes everything in it. This can take some seconds.
    pub(crate) fn delete(self) -> Result<(), Error> {
        remove_all(&self.dir).map_err(|error| {
            Error::failed(format!("could not delete {}", self.dir.display()), error)
        })
    }
}

/// The path of every [`Trash`] in `parent`.
fn left_in(parent: &Path) -> io::Result<Vec<PathBuf>> {
    let mut left = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_name().as_bytes().starts_with(TRASH.as_bytes()) {
            left.push(entry.path());
        }
    }
    Ok(left)
}

#[cfg(test)]
mod tests;
