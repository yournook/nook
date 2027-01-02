//! What Git ignores in a worktree, noted before something runs there that can change the rules.
//!
//! Often only a line of a `.gitignore` keeps a secret out of every commit. Once the file is deleted
//! or another commit is checked out, the secret looks like any other new file.
//!
//! The [note](Ignored::write) is a file, because the next daemon needs it too. It has each path as
//! Git lists it, so all of a `node_modules` is one entry.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::{TaskGit, paths};
use crate::Error;
use crate::repository::git::{Git, STATUS};
use crate::repository::prepared::made::is_below;
use crate::system::files::{file_error, read_if_exists, remove};
use crate::system::private;

/// What the entries of the note begin with.
const IGNORED: u8 = b'!';
const TRACKED: u8 = b'=';

/// The last entry of the note. Without it, something is missing.
const END: &[u8] = b"end";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Ignored {
    /// Files and whole directories.
    paths: HashSet<PathBuf>,
    /// The rules do not count for these, although they are in or are one of the `paths`.
    tracked: HashSet<PathBuf>,
}

impl Ignored {
    /// Also for a new file below an ignored directory.
    pub(crate) fn has(&self, path: &Path) -> bool {
        is_below(&self.paths, path) && !self.tracked.contains(path)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// What was ignored `earlier` or is now. Somebody can have committed such a path meanwhile, and
    /// nook still leaves it out.
    pub(crate) fn and(self, earlier: Self) -> Self {
        let has = |path: &PathBuf| self.has(path) || earlier.has(path);
        let tracked = self.tracked.union(&earlier.tracked);
        let tracked = tracked.filter(|path| !has(path)).cloned().collect();
        let mut paths = earlier.paths;
        paths.extend(self.paths);
        Self { paths, tracked }
    }

    /// It is on the disk once this returns.
    pub(crate) fn write(&self, at: &Path) -> Result<(), Error> {
        let mut note = Vec::new();
        for (kind, paths) in [(IGNORED, &self.paths), (TRACKED, &self.tracked)] {
            for path in paths {
                note.push(kind);
                note.extend(path.as_os_str().as_bytes());
                note.push(0);
            }
        }
        note.extend(END);
        private::replace(at, &note).map_err(|error| file_error(at, &error))
    }

    /// Fails if there is no note, or not all of one.
    pub(crate) fn read(at: &Path) -> Result<Self, Error> {
        let damaged = |how| Error::other(format!("{} {how}", at.display()));
        let note = read_if_exists(at)?.ok_or_else(|| damaged("is gone"))?;
        let mut entries: Vec<&[u8]> = note.split(|&byte| byte == 0).collect();
        if entries.pop() != Some(END) {
            return Err(damaged("is damaged"));
        }
        let mut ignored = Self::default();
        for entry in entries {
            let path = |path| PathBuf::from(OsStr::from_bytes(path));
            match entry {
                [IGNORED, name @ ..] => ignored.paths.insert(path(name)),
                [TRACKED, name @ ..] => ignored.tracked.insert(path(name)),
                _ => return Err(damaged("is damaged")),
            };
        }
        Ok(ignored)
    }
}

impl TaskGit {
    /// A file that is only staged is ignored like any other.
    pub(crate) fn ignored(&self) -> Result<Ignored, Error> {
        let copy = self.index.with_extension("own");
        // Git reads only the files again that are not as in the index of the worktree.
        let found = self.copy_own(&copy).and_then(|_| {
            let git = |args: &[&str]| self.git_in(&self.worktree, &copy, args);
            git(&["read-tree", "--reset", "HEAD"]).run()?;
            self.ignored_by(git)
        });
        remove(&copy)?;
        found
    }

    fn ignored_by(&self, git: impl Fn(&[&str]) -> Git) -> Result<Ignored, Error> {
        let tracked = git(&["ls-files", "-z"]).bytes()?;
        let mut tracked: HashSet<PathBuf> = paths(&tracked).into_iter().collect();
        let status = git(&STATUS);
        // Git names a directory as a whole only if a rule is for the directory itself.
        let status = status.args(["--ignored=matching", "--ignore-submodules=dirty"]);
        let status = status.bytes()?;
        let entries = status.split(|&byte| byte == 0);
        let ignored = entries.filter_map(|entry| entry.strip_prefix(b"!! "));
        let mut paths: HashSet<PathBuf> = ignored
            .map(|path| path.strip_suffix(b"/").unwrap_or(path))
            .map(|path| OsStr::from_bytes(path).into())
            .collect();
        paths.extend(self.ignored_around(&tracked)?);
        tracked.retain(|path| is_below(&paths, path));
        Ok(Ignored { paths, tracked })
    }

    /// The ignored directories with `tracked` files. Git names only the other files in them.
    fn ignored_around(&self, tracked: &HashSet<PathBuf>) -> Result<Vec<PathBuf>, Error> {
        let dirs = tracked.iter().flat_map(|path| path.ancestors().skip(1));
        let dirs: HashSet<&[u8]> = dirs.map(|dir| dir.as_os_str().as_bytes()).collect();
        let dirs: Vec<&[u8]> = dirs.into_iter().filter(|dir| !dir.is_empty()).collect();
        let check = ["check-ignore", "--no-index", "-z", "--stdin"];
        let ignored = self.fed(&self.index, &check, &dirs.join(&0), Git::find)?;
        Ok(paths(&ignored.unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests;
