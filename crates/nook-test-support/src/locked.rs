//! A file that cannot be deleted, not even by its owner. Linux has that only for the superuser.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::starting;

/// Keeps a file from being deleted or renamed, until it is dropped.
#[derive(Debug)]
pub struct Locked {
    dir: PathBuf,
}

impl Locked {
    /// Locks `file`, which stays somewhere in `dir`, also if a directory above it is moved.
    ///
    /// # Panics
    ///
    /// Panics if the file cannot be locked.
    pub fn new(dir: &Path, file: &Path) -> Self {
        assert!(chflags(&["uchg"], file), "{}", file.display());
        Self {
            dir: dir.to_owned(),
        }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        chflags(&["-R", "nouchg"], &self.dir);
    }
}

fn chflags(args: &[&str], path: &Path) -> bool {
    let mut command = Command::new("/usr/bin/chflags");
    command.args(args).arg(path);
    let child = {
        let _starting = starting();
        command.spawn()
    };
    child.is_ok_and(|mut child| child.wait().is_ok_and(|status| status.success()))
}
