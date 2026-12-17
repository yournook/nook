//! The lock that serializes the operations changing a repository's metadata.
//!
//! Concurrent `git worktree add` and `git worktree remove` in one repository
//! corrupt each other. One reads every entry of `.git/worktrees` while another
//! has half created or half deleted its own, and fails with errors such as
//! "failed to read .git/worktrees/X/commondir". Git's own lock files do not
//! prevent it (`docs/platform-behavior.md`, section 5). So the operations that
//! add or remove worktrees and branches take a [`ProjectLock`] first and run
//! one at a time per project.
//!
//! The lock is one exclusive `flock` on the file `nook.lock` in the
//! repository's Git common directory. Every path inside the repository or any
//! of its worktrees maps to the same file, so the lock is per project: two
//! projects never wait for each other. Operations inside a single worktree,
//! such as commits, do not take it.
//!
//! Because it is a file lock, it also holds across processes, and the OS
//! releases it when the holder dies, so a crash leaves no stale lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::project::find_repository;

/// The name of the lock file inside the Git common directory.
const LOCK_FILE: &str = "nook.lock";

/// Exclusive access to the repository metadata of one project, held until the
/// guard is dropped, or until the process dies for any reason.
///
/// The standard library opens files with `O_CLOEXEC`, so a child process
/// started with `Command` does not inherit the descriptor and cannot keep the
/// lock after its holder is gone.
#[derive(Debug)]
pub struct ProjectLock(
    #[expect(
        dead_code,
        reason = "the file is held open for its lock and never read"
    )]
    File,
);

impl ProjectLock {
    /// Takes the lock of the project that contains `repo`, waiting until
    /// whoever holds it releases it. `repo` is any path inside the repository
    /// or one of its worktrees.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`find_repository`], and [`Error::ProjectLock`]
    /// if the lock file cannot be created or locked.
    pub fn acquire(repo: &Path) -> Result<Self, Error> {
        let (file, path) = open(repo)?;
        file.lock().map_err(|source| Error::ProjectLock {
            path: path.clone(),
            source,
        })?;
        Ok(Self(file))
    }

    /// Takes the lock like [`acquire`](Self::acquire) if it is free, and
    /// returns `None` if another holder has it, without waiting.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`acquire`](Self::acquire).
    pub fn try_acquire(repo: &Path) -> Result<Option<Self>, Error> {
        let (file, path) = open(repo)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(Error::ProjectLock { path, source }),
        }
    }
}

/// Opens the lock file of the project that contains `repo`, creating it.
fn open(repo: &Path) -> Result<(File, PathBuf), Error> {
    let path = find_repository(repo)?.join(LOCK_FILE);
    // No truncation: the file is never read or written, only locked.
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|source| Error::ProjectLock {
            path: path.clone(),
            source,
        })?;
    Ok((file, path))
}
