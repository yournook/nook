//! The index of a worktree, as it was before an update.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::raw::Raw;
use super::word;
use crate::Error;
use crate::repository::git::git;
use crate::system::below::copy;
use crate::system::files::{file_error, read_if_exists};
use crate::system::paths::is_there;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Index {
    pub(super) path: Raw,
    /// Whether somebody else had its lock before the update.
    was_locked: bool,
    /// Nook could not put it back.
    pub(super) is_left: bool,
}

/// It is put back with [`put`](Self::put). Nobody else writes the index until this is gone.
#[derive(Debug)]
pub(super) struct Locked {
    lock: PathBuf,
    path: PathBuf,
    is_put: bool,
}

impl Index {
    /// `None` if there is none yet.
    pub(super) fn read(git_dir: &Path) -> Result<Option<Self>, Error> {
        let path = git_dir.join("index");
        if !is_there(&path)? {
            return Ok(None);
        }
        Ok(Some(Self {
            was_locked: is_there(&lock_of(&path))?,
            path: path.into(),
            is_left: false,
        }))
    }

    pub(super) fn size(&self) -> Result<u64, Error> {
        let found = fs::metadata(&*self.path).map_err(|error| file_error(&self.path, &error))?;
        Ok(found.len())
    }

    pub(super) fn keep(&self, to: &Path) -> Result<(), Error> {
        let copied = File::open(&*self.path).and_then(|from| copy(&from, &File::create(to)?));
        copied.map_err(|error| file_error(&self.path, &error))
    }

    /// Whether it has the same bytes as the `copy`.
    pub(super) fn is_as(&self, copy: &Path) -> bool {
        let [now, before] = [&*self.path, copy].map(|path| read_if_exists(path).ok().flatten());
        now.is_some() && now == before
    }

    /// For a shell.
    pub(super) fn command(&self, copy: &Path) -> Option<String> {
        Some(format!("cp -p {} {}", word(copy)?, word(&self.path)?))
    }

    /// Git of the update does not run anymore. Its lock is there if it was killed, and so is the one
    /// of a nook that was killed. That of somebody else stays: Git had the index for itself as long
    /// as it wrote files, and the last one is from `last_file`.
    pub(super) fn remove_stale_lock(
        &self,
        copy: &Path,
        was_killed: bool,
        last_file: Option<SystemTime>,
    ) -> Result<(), Error> {
        let lock = lock_of(&self.path);
        let failed = |error| file_error(&lock, &error);
        if self.was_locked {
            return Ok(());
        }
        let Some(bytes) = read_if_exists(&lock)? else {
            return Ok(());
        };
        let is_from_nook = || Ok(!bytes.is_empty() && fs::read(copy)?.starts_with(&bytes));
        let is_from_git = || {
            let made = fs::symlink_metadata(&lock)?.modified()?;
            Ok(last_file.is_some_and(|last| made <= last))
        };
        if was_killed || is_from_nook().map_err(failed)? || is_from_git().map_err(failed)? {
            fs::remove_file(&lock).map_err(failed)?;
        }
        Ok(())
    }

    /// With the lock of Git, and already with everything that the index had.
    pub(super) fn lock(&self, copy_of_it: &Path) -> Result<Locked, Error> {
        let lock = lock_of(&self.path);
        let mut options = OpenOptions::new();
        let new = options.write(true).create_new(true).open(&lock);
        let new = new.map_err(|error| file_error(&lock, &error))?;
        // From here on, it goes if this fails.
        let locked = Locked {
            path: self.path.to_path_buf(),
            lock,
            is_put: false,
        };
        let copied = File::open(copy_of_it).and_then(|from| copy(&from, &new));
        copied.map_err(|error| file_error(&locked.lock, &error))?;
        Ok(locked)
    }
}

impl Locked {
    pub(super) fn put(mut self) -> Result<(), Error> {
        fs::rename(&self.lock, &self.path).map_err(|error| file_error(&self.path, &error))?;
        self.is_put = true;
        Ok(())
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // Then it can be that of somebody else by now.
        if !self.is_put {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

fn lock_of(index: &Path) -> PathBuf {
    index.with_added_extension("lock")
}

/// Without what Git knows of the files on the disk. Those of a `copy`, or as they are now.
pub(super) fn entries(place: &Path, copy: Option<&Path>) -> Result<Vec<u8>, Error> {
    let list = git(place, ["ls-files", "--stage", "-z"]);
    match copy {
        Some(copy) => list.env("GIT_INDEX_FILE", copy).bytes(),
        None => list.bytes(),
    }
}

/// The entries of files that are not in `touched`.
pub(super) fn others_in<'e>(touched: &BTreeSet<&Path>, entries: &'e [u8]) -> Vec<&'e [u8]> {
    let entries = entries.split(|byte| *byte == 0);
    entries
        .filter(|entry| {
            let path = entry.splitn(2, |byte| *byte == b'\t').nth(1);
            path.is_some_and(|path| !touched.contains(Path::new(OsStr::from_bytes(path))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use nook_test_support::TempHome;

    use super::*;

    #[test]
    fn the_lock_goes_if_the_index_is_not_put_back() {
        let home = TempHome::new();
        let (path, copy) = (home.path().join("index"), home.path().join("copy"));
        fs::write(&path, "now").unwrap();
        fs::write(&copy, "before").unwrap();
        let index = Index::read(home.path()).unwrap().unwrap();
        let lock = lock_of(&path);

        index.lock(&home.path().join("nothing")).unwrap_err();
        assert!(!lock.exists());
        let locked = index.lock(&copy).unwrap();
        assert!(lock.exists());
        index.lock(&copy).unwrap_err();
        assert!(lock.exists(), "it is not that of the second one");
        drop(locked);
        assert!(!lock.exists());
        assert_eq!(fs::read(&path).unwrap(), b"now");

        index.lock(&copy).unwrap().put().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"before");
    }
}
