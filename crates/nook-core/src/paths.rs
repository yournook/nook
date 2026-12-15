//! Locations of nook's files on disk.

use std::path::PathBuf;

use crate::Error;

/// Returns the nook data directory, `~/.nook`, without creating it.
///
/// # Errors
///
/// Returns [`Error::HomeDirNotFound`] if the home directory cannot be determined.
pub fn nook_dir() -> Result<PathBuf, Error> {
    std::env::home_dir()
        .map(|home| home.join(".nook"))
        .ok_or(Error::HomeDirNotFound)
}
