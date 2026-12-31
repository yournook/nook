//! What is not committed in the worktree of a task, before the worktree goes.
//!
//! `git status` would run in each submodule, with settings that an agent can write and that can
//! name programs. So [`compare_submodule`](TaskGit::compare_submodule) compares them, which uses
//! only their objects.

use std::path::{Path, PathBuf};

use super::{Compared, TaskGit, gitlinks, known_path, paths};
use crate::Error;
use crate::repository::git::STATUS;
use crate::system::files::remove;

#[derive(Debug)]
pub(crate) struct Uncommitted {
    pub(crate) changes: Vec<String>,
    /// Also of those that are not filled in, but without those in other submodules.
    pub(crate) submodules: Vec<PathBuf>,
}

impl TaskGit {
    /// What is staged counts too. Ignored files count only in a submodule without a repository,
    /// because nothing says which files it had. A file that a sparse checkout leaves out is no
    /// change.
    pub(crate) fn uncommitted(&self) -> Result<Uncommitted, Error> {
        let copy = self.index.with_extension("own");
        let found = self
            .copy_marked(&copy)
            .and_then(|copied| self.uncommitted_in(copied.map(|_| &*copy)));
        remove(&copy)?;
        found
    }

    fn uncommitted_in(&self, copy: Option<&Path>) -> Result<Uncommitted, Error> {
        let git = |args: &[&str]| match copy {
            Some(copy) => self.git_in(&self.worktree, copy, args),
            None => self.git_with_its_index(args),
        };
        let status = git(&STATUS);
        let mut changes = status.args(["--ignore-submodules=dirty"]).entries()?;
        let entries = git(&["ls-files", "--stage", "-z"]).text()?;
        let mut submodules = Vec::new();
        for (path, commit) in gitlinks(&entries) {
            let path = known_path(path)?;
            self.compare_submodule(path, commit, Compared::All, &mut changes)?;
            submodules.push(path.to_path_buf());
        }
        Ok(Uncommitted {
            changes,
            submodules,
        })
    }

    /// For a submodule without `.git`, also ignored files. The paths are relative to the worktree.
    pub(super) fn files_without_repository(&self, path: &Path) -> Result<Vec<PathBuf>, Error> {
        // There is no such index, so Git knows nothing about the submodule.
        let none = self.index.with_extension("none");
        let list = ["ls-files", "--others", "-z"];
        // Git does not look into another submodule around the directory.
        let list = self.git_in(&self.worktree.join(path), &none, list);
        let files = paths(&list.bytes()?).into_iter();
        Ok(files.map(|file| path.join(file)).collect())
    }

    /// Uses only the index and the objects of the repository in the submodule.
    pub(super) fn staged_in(&self, path: &Path, commit: &str) -> Result<Vec<PathBuf>, Error> {
        let index = self.place_in(path, "index")?;
        let objects = self.place_in(path, "objects")?;
        let differs = [
            "diff-index",
            "--cached",
            "--name-only",
            "-z",
            "--ignore-submodules=dirty",
            commit,
        ];
        let differs = self.git_in_submodule(path, &index, &objects, &differs);
        Ok(paths(&differs.bytes()?))
    }
}

#[cfg(test)]
mod tests;
