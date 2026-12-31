//! The lock that serializes the operations changing a repository's metadata.
//!
//! Concurrent `git worktree add` and `git worktree remove` in one repository corrupt each other.
//! One reads every entry of `.git/worktrees` while another has half created or half deleted its
//! own, and fails with errors such as "failed to read .git/worktrees/X/commondir". Git's own lock
//! files do not prevent it (`docs/platform-behavior.md`, section 5). So the operations that add or
//! remove worktrees and branches take a [`ProjectLock`] first and run one at a time per project.
//!
//! The lock is one exclusive `flock` on the file
//! [`NookDir::project_lock`](crate::system::paths::NookDir::project_lock), outside the repository,
//! because nook writes nothing of its own there. A repository is registered as one project only, so
//! two projects never wait for each other. Operations inside a single worktree, such as commits, do
//! not take it.
//!
//! Nobody has the lock while the files of a worktree are [written](crate::run::worktree::making),
//! which can take long. Whoever only [compares](ProjectLock::acquire_to_compare) the refs does not
//! wait for the rest of its creation either, so a task whose worktree is ready goes on. It does
//! wait for whoever removes a branch or commits to it and records that as one step. So those who
//! compare and the one who [creates](ProjectLock::acquire_to_create) share the lock, and nobody
//! else has it meanwhile. A second lock lets only one create at a time.
//!
//! Because it is a file lock, it also holds across processes, and a crash leaves no stale lock.

use std::fs::{File, TryLockError};
use std::io::{self, Write as _};
use std::path::Path;

use crate::Error;
use crate::system::private;

/// Exclusive access to the repository metadata of one project, held until the guard is dropped, or
/// until the process dies.
///
/// The standard library opens files with `O_CLOEXEC`, so a child started with `Command` does not
/// inherit the descriptor and cannot keep the lock after its holder is gone.
///
/// The project registry and the daemon of a data directory have such a lock too.
#[derive(Debug)]
pub struct ProjectLock(File);

impl ProjectLock {
    /// Takes the lock on the file `path`, the
    /// [`NookDir::project_lock`](crate::system::paths::NookDir::project_lock) of the project,
    /// waiting until whoever holds it releases it.
    pub fn acquire(path: &Path) -> Result<Self, Error> {
        let file = open(path)?;
        file.lock().map_err(lock_error(path))?;
        Ok(Self(file))
    }

    /// Takes the lock to read the branches and what is recorded of the tasks. Others can do that at
    /// the same time, and one can [create](Self::acquire_to_create) a worktree.
    pub(crate) fn acquire_to_compare(path: &Path) -> Result<Self, Error> {
        let file = open(path)?;
        file.lock_shared().map_err(lock_error(path))?;
        Ok(Self(file))
    }

    /// Takes the lock to create a worktree, and its branch if there is none. The state of its task
    /// has to say already that the branch can change, because others can
    /// [compare](Self::acquire_to_compare) the refs meanwhile. The second lock is the turn to
    /// create.
    pub(crate) fn acquire_to_create(path: &Path) -> Result<(Self, Self), Error> {
        // The turn first: two that share the lock already could not wait for each other.
        let turn = Self::acquire(&path.with_file_name("create.lock"))?;
        Ok((Self::acquire_to_compare(path)?, turn))
    }

    /// Like [`acquire`](Self::acquire), but returns `None` without waiting if another holder has
    /// it.
    pub fn try_acquire(path: &Path) -> Result<Option<Self>, Error> {
        let file = open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(lock_error(path)(source)),
        }
    }

    /// Replaces the contents of the lock file with `text`, which says who holds it.
    pub(crate) fn write(&mut self, text: &str) -> io::Result<()> {
        self.0.set_len(0)?;
        self.0.write_all(text.as_bytes())
    }
}

fn open(path: &Path) -> Result<File, Error> {
    // No truncation: it can say who holds the lock, see `ProjectLock::write`.
    private::create_parent(path)
        .and_then(|()| private::file().write(true).truncate(false).open(path))
        .map_err(lock_error(path))
}

pub(crate) fn lock_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| Error::failed(format!("could not lock {}", path.display()), source)
}

#[cfg(test)]
mod tests;
