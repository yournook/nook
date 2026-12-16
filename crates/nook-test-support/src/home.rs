use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

use crate::git::isolate_git;

/// A temporary home directory with a path short enough for a Unix socket.
///
/// Socket paths are limited to about 104 bytes on macOS, and the default
/// temporary directory there is much longer. The directory is removed when the
/// value is dropped. Tests also use it as their scratch space.
#[derive(Debug)]
pub struct TempHome {
    _dir: TempDir,
    path: PathBuf,
}

impl TempHome {
    /// Creates a directory under `/tmp`.
    ///
    /// # Panics
    ///
    /// Panics if the directory cannot be created.
    #[must_use]
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("nk")
            .tempdir_in("/tmp")
            .expect("temporary home should be created");
        let path = dir
            .path()
            .canonicalize()
            .expect("temporary home should resolve");
        Self { _dir: dir, path }
    }

    /// The home directory, with symbolic links resolved (`/tmp` is a link to
    /// `/private/tmp` on macOS).
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The nook data directory inside the home, `<home>/.nook`. It is not
    /// created.
    #[must_use]
    pub fn nook_dir(&self) -> PathBuf {
        self.path.join(".nook")
    }

    /// Builds a command to run with this home as its whole environment:
    /// `HOME` and `XDG_CONFIG_HOME` point inside the home, `NOOK_LOG` is
    /// removed, and Git is isolated as by [`isolate_git`].
    #[must_use]
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        isolate_git(&mut command)
            .env("HOME", &self.path)
            .env("XDG_CONFIG_HOME", self.path.join(".config"))
            .env_remove("NOOK_LOG");
        command
    }
}

impl Default for TempHome {
    fn default() -> Self {
        Self::new()
    }
}
