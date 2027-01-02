//! The lock that serializes the operations changing a repository's metadata.
//!
//! Concurrent `git worktree add` and `git worktree remove` in one repository corrupt each other,
//! and Git's own lock files do not prevent it (`docs/platform-behavior.md`, section 5). So whoever
//! adds or removes worktrees and branches takes a [`ProjectLock`] first.
//!
//! The file is outside the repository, see
//! [`NookDir::project_lock`](crate::system::paths::NookDir::project_lock). As a file lock, it also
//! holds across processes, and a crash leaves no stale lock.
//!
//! Nobody has the lock while the files of a worktree are [written](crate::run::worktree::making),
//! which can take long. Those who only [compare](ProjectLock::acquire_to_compare) the refs share it
//! with the one who [creates](ProjectLock::acquire_to_create) a worktree, but wait for whoever
//! removes a branch or commits to it. A second lock lets only one create at a time.

use std::fs::{File, TryLockError};
use std::io::{self, Write as _};
use std::path::Path;

use crate::Error;
use crate::system::private;

/// Held until the guard is dropped, or until the process dies. The standard library opens files
/// with `O_CLOEXEC`, so a child keeps the lock at most until its program starts.
///
/// The project registry and the daemon of a data directory have such a lock too.
#[derive(Debug)]
pub struct ProjectLock(File);

impl ProjectLock {
    pub fn acquire(path: &Path) -> Result<Self, Error> {
        let file = open(path)?;
        file.lock().map_err(lock_error(path))?;
        Ok(Self(file))
    }

    /// To read the branches and what is recorded of the tasks. Others can do that at the same time,
    /// and one can [create](Self::acquire_to_create) a worktree.
    pub(crate) fn acquire_to_compare(path: &Path) -> Result<Self, Error> {
        let file = open(path)?;
        file.lock_shared().map_err(lock_error(path))?;
        Ok(Self(file))
    }

    /// To create a worktree. The state of its task has to say already that the branch can change,
    /// because others can [compare](Self::acquire_to_compare) the refs meanwhile. The second lock
    /// is the turn to create.
    pub(crate) fn acquire_to_create(path: &Path) -> Result<(Self, Self), Error> {
        // The turn first: two that share the lock already could not wait for each other.
        let turn = Self::acquire(&path.with_file_name("create.lock"))?;
        Ok((Self::acquire_to_compare(path)?, turn))
    }

    pub fn try_acquire(path: &Path) -> Result<Option<Self>, Error> {
        let file = open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(lock_error(path)(source)),
        }
    }

    pub(crate) fn write(&mut self, text: &str) -> io::Result<()> {
        self.0.set_len(0)?;
        self.0.write_all(text.as_bytes())
    }
}

/// Closing the file is not enough. A child that another thread starts at this moment has a copy of
/// it until its program starts, and the lock would be held as long.
impl Drop for ProjectLock {
    fn drop(&mut self) {
        // If this fails, closing the file is what is left.
        let _ = self.0.unlock();
    }
}

fn open(path: &Path) -> Result<File, Error> {
    private::create_parent(path)
        .and_then(|()| private::file().write(true).truncate(false).open(path))
        .map_err(lock_error(path))
}

pub(crate) fn lock_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| Error::failed(format!("could not lock {}", path.display()), source)
}

#[cfg(test)]
mod tests;
