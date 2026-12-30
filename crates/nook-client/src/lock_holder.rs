//! Who holds the lock that makes a daemon the only one in its data directory.

use std::fs::{File, TryLockError};
use std::io::{self, Read as _};
use std::path::Path;

use nook_protocol::Error;
use nook_protocol::paths::NookDir;
use rustix::process::Pid;

/// Who holds the lock of a data directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockHolder {
    /// No daemon runs.
    Nobody,
    /// A daemon runs, or is starting or stopping. Its process ID is `None` in
    /// the moment between taking the lock and writing the ID.
    Daemon(Option<Pid>),
}

impl LockHolder {
    /// Finds out who holds the lock of `nook`, without creating anything.
    ///
    /// Takes the lock for a moment if it is free. A daemon that starts in that
    /// moment exits as if another one were running.
    ///
    /// # Errors
    ///
    /// Fails if the lock file cannot be read or locked.
    pub fn find(nook: &NookDir) -> Result<Self, Error> {
        let path = nook.daemon_lock();
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::Nobody),
            Err(error) => return Err(lock_error(&path)(error)),
        };
        match file.try_lock_shared() {
            Ok(()) => return Ok(Self::Nobody),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(source)) => return Err(lock_error(&path)(source)),
        }
        let mut content = String::new();
        file.read_to_string(&mut content)
            .map_err(lock_error(&path))?;
        Ok(Self::Daemon(
            content.trim().parse().ok().and_then(Pid::from_raw),
        ))
    }
}

fn lock_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| Error::failed(format!("could not lock {}", path.display()), source)
}

#[cfg(test)]
mod tests;
