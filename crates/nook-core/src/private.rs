//! Files and directories that only their owner can access.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Creates `dir` and what is missing above it. A directory that exists keeps its mode.
pub(crate) fn create_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// Creates the directory that `path` is in, see [`create_dir`].
pub(crate) fn create_parent(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), create_dir)
}

/// The options to open a file that is created if there is none. The caller adds what it does
/// with the file. One that exists keeps its mode.
pub(crate) fn file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.create(true).mode(0o600);
    options
}

/// Writes `contents` to `path` through another file and a rename. So whoever reads `path`,
/// also after a crash, finds all of the old contents or all of the new ones.
pub(crate) fn replace(path: &Path, contents: &[u8]) -> io::Result<()> {
    /// Tells the files apart that are being written at the same time.
    static WRITES: AtomicU64 = AtomicU64::new(0);

    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let partial = path.with_added_extension(format!("{write}.partial"));
    let mut file = file().write(true).truncate(true).open(&partial)?;
    let written = { file.write_all(contents) }
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&partial, path));
    if let Err(error) = written {
        // For example on a full disk, where each attempt would leave another one.
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    // Without this, a crash could undo the rename.
    path.parent()
        .map_or(Ok(()), |dir| File::open(dir)?.sync_all())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nook_test_support::TempHome;

    use super::replace;

    #[test]
    fn a_file_that_cannot_be_replaced_leaves_nothing_next_to_it() {
        let home = TempHome::new();
        let dir = home.path().join("dir");
        fs::create_dir_all(dir.join("is-a-directory/file")).unwrap();

        replace(&dir.join("is-a-directory"), b"x").unwrap_err();

        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}
