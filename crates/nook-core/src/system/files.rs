//! Reading and removing files that an agent can have changed, and finding out what is there.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;

use crate::Error;

pub(crate) use gone::is_gone;

mod gone;

/// The content of the file at `path`, or `None` if there is none.
pub(crate) fn read_if_exists(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let read = || {
        let mut content = Vec::new();
        // The agent can put a FIFO in its place, which would wait for a writer.
        OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NONBLOCK.bits().cast_signed())
            .open(path)?
            .read_to_end(&mut content)?;
        Ok::<_, std::io::Error>(content)
    };
    match read() {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(file_error(path, &error)),
    }
}

pub(crate) fn remove(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(file_error(path, &error)),
        _ => Ok(()),
    }
}

pub(crate) fn remove_dir(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(file_error(path, &error)),
        _ => Ok(()),
    }
}

pub(crate) fn file_error(path: &Path, error: &std::io::Error) -> Error {
    Error::other(format!("could not use {}: {error}", path.display()))
}

/// The canonical form of `path`, which git prints for worktrees. If `path` no
/// longer exists, that of the nearest directory above it that does is used.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical(parent).join(name),
            _ => path.to_path_buf(),
        })
}
