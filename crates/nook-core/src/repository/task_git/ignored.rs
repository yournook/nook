//! What Git ignores in a worktree, noted before something runs there that can change the rules.
//!
//! Often only a line of a `.gitignore` keeps a secret out of every commit. Once the file is deleted
//! or another commit is checked out, the secret looks like any other new file.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::{TaskGit, paths};
use crate::Error;
use crate::repository::git::{Git, STATUS};
use crate::repository::prepared::made::is_below;

#[derive(Debug, Clone, Default)]
pub(crate) struct Ignored {
    /// Files and whole directories.
    paths: HashSet<PathBuf>,
    /// The rules do not count for these, also if they are below an ignored directory.
    tracked: HashSet<PathBuf>,
}

impl Ignored {
    /// Also for a new file below an ignored directory.
    pub(crate) fn has(&self, path: &Path) -> bool {
        is_below(&self.paths, path) && !self.tracked.contains(path)
    }

    pub(crate) fn paths(&self) -> &HashSet<PathBuf> {
        &self.paths
    }
}

impl TaskGit {
    /// Goes by the index of the worktree itself.
    pub(crate) fn ignored(&self) -> Result<Ignored, Error> {
        let tracked = self.git_with_its_index(&["ls-files", "-z"]).bytes()?;
        let tracked: HashSet<PathBuf> = paths(&tracked).into_iter().collect();
        let status = self.git_with_its_index(&STATUS);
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
