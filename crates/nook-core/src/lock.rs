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
//! The lock is one exclusive `flock` on the file
//! [`NookDir::project_lock`](crate::paths::NookDir::project_lock), outside the
//! repository, because nook writes nothing of its own there. A repository is
//! registered as one project only, so the lock is per repository, and two
//! projects never wait for each other. Operations inside a single worktree,
//! such as commits, do not take it.
//!
//! Because it is a file lock, it also holds across processes, and the OS
//! releases it when the holder dies, so a crash leaves no stale lock.

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use crate::Error;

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
    /// Takes the lock on the file `path`, which is the
    /// [`NookDir::project_lock`](crate::paths::NookDir::project_lock) of the
    /// project, waiting until whoever holds it releases it.
    ///
    /// # Errors
    ///
    /// Fails if the lock file cannot be created or locked.
    pub fn acquire(path: &Path) -> Result<Self, Error> {
        let file = open(path)?;
        file.lock().map_err(lock_error(path))?;
        Ok(Self(file))
    }

    /// Takes the lock like [`acquire`](Self::acquire) if it is free, and
    /// returns `None` if another holder has it, without waiting.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`acquire`](Self::acquire).
    pub fn try_acquire(path: &Path) -> Result<Option<Self>, Error> {
        let file = open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(source)) => Err(lock_error(path)(source)),
        }
    }
}

/// Opens the lock file `path`, creating it and its directory.
fn open(path: &Path) -> Result<File, Error> {
    if let Some(dir) = path.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(lock_error(path))?;
    }
    // No truncation: the file is never read or written, only locked.
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(lock_error(path))
}

fn lock_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| Error::failed(format!("could not lock {}", path.display()), source)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use nook_test_support::TempHome;

    use super::ProjectLock;

    #[test]
    fn the_lock_file_and_its_directory_are_private_and_the_file_is_never_emptied() {
        let home = TempHome::new();
        let path = home.path().join("projects/app/git.lock");
        drop(ProjectLock::acquire(&path).unwrap());
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);

        fs::write(&path, "kept").unwrap();
        drop(ProjectLock::try_acquire(&path).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "kept");
    }
}
