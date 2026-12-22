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

use std::fs::{File, TryLockError};
use std::io::{self, Write as _};
use std::path::Path;

use crate::Error;
use crate::private;

/// Exclusive access to the repository metadata of one project, held until the
/// guard is dropped, or until the process dies for any reason.
///
/// The standard library opens files with `O_CLOEXEC`, so a child process
/// started with `Command` does not inherit the descriptor and cannot keep the
/// lock after its holder is gone.
///
/// The project registry and the daemon of a data directory have such a lock too.
#[derive(Debug)]
pub struct ProjectLock(File);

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

    /// Replaces the contents of the lock file with `text`, which says who holds it.
    pub(crate) fn write(&mut self, text: &str) -> io::Result<()> {
        self.0.set_len(0)?;
        self.0.write_all(text.as_bytes())
    }
}

/// Opens the lock file `path`, creating it and its directory.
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
