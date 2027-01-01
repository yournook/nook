//! Whose nook it is. Only the app that a person installs may open the one of that person.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

/// The home directory in which `.nook` is.
pub fn home() -> Result<PathBuf, String> {
    if cfg!(feature = "installed") {
        return std::env::home_dir().ok_or_else(|| "You have no home directory.".to_owned());
    }
    match std::env::var_os("NOOK_APP_HOME") {
        Some(home) if Path::new(&home).is_absolute() => Ok(home.into()),
        _ => Err(
            "This is a build for developers, which never opens your own nook. Set \
                  NOOK_APP_HOME to the home directory of another one, such as /tmp/nook-dev."
                .to_owned(),
        ),
    }
}

/// Where the app keeps what it remembers itself.
#[must_use]
pub fn own_files(home: &Path) -> PathBuf {
    home.join("Library/Application Support/nook")
}

/// Writes one of the [`own_files`], with what the person chose.
pub(crate) fn keep(file: &Path, chosen: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        let mut private = fs::DirBuilder::new();
        private.recursive(true).mode(0o700).create(dir)?;
    }
    fs::write(file, chosen)
}
