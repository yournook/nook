//! What is not committed in the worktree of a task, before the worktree goes.
//!
//! `git status` would run in each submodule with the settings of that submodule, which an agent
//! can write, and which can name programs. So the submodules are compared here, with
//! [`compare_submodule`](TaskGit::compare_submodule), which uses only their objects.

use std::path::{Path, PathBuf};

use super::{Compared, TaskGit, gitlinks, known_path, paths, remove};
use crate::Error;
use crate::git::STATUS;

/// What [`TaskGit::uncommitted`] found.
#[derive(Debug)]
pub(crate) struct Uncommitted {
    /// The changes as [`STATUS`] prints them, also those in submodules.
    pub(crate) changes: Vec<String>,
    /// The paths of the submodules, also of those that are not filled in, but without those in
    /// other submodules.
    pub(crate) submodules: Vec<PathBuf>,
}

impl TaskGit {
    /// What is not committed in the worktree. What somebody has staged there or in a submodule
    /// counts too. Ignored files do not, but those in a submodule without a repository do,
    /// because nothing says which files it had. A file that a sparse checkout leaves out is no
    /// change, whatever the index of the worktree says.
    ///
    /// # Errors
    ///
    /// Fails if git fails, or if a submodule cannot be compared.
    pub(crate) fn uncommitted(&self) -> Result<Uncommitted, Error> {
        let copy = self.index.with_extension("own");
        let found = self
            .copy_marked(&copy)
            .and_then(|copied| self.uncommitted_in(copied.map(|_| &*copy), |_| true));
        remove(&copy)?;
        found
    }

    /// What [`uncommitted`](Self::uncommitted) would find after a commit of what this index has.
    pub(crate) fn uncommitted_after_commit(&self) -> Result<Uncommitted, Error> {
        // The second letter is about the worktree. The first one is about what the commit has.
        self.uncommitted_in(Some(&self.index), |change| {
            change.as_bytes().get(1) != Some(&b' ')
        })
    }

    /// What differs from `copy`, that of the index of the worktree itself, or else from that index.
    /// Outside of the submodules, only what `counts`.
    fn uncommitted_in(
        &self,
        copy: Option<&Path>,
        counts: impl Fn(&str) -> bool,
    ) -> Result<Uncommitted, Error> {
        let git = |args: &[&str]| match copy {
            Some(copy) => self.git_in(&self.worktree, copy, args),
            None => self.git_with_its_index(args),
        };
        let status = git(&STATUS);
        let mut changes = status.args(["--ignore-submodules=dirty"]).entries()?;
        changes.retain(|change| counts(change));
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

    /// The files in the directory of the submodule at `path`, which has no `.git`, also ignored
    /// ones. The paths are relative to the worktree.
    pub(super) fn files_without_repository(&self, path: &Path) -> Result<Vec<PathBuf>, Error> {
        // There is no such index, so Git knows nothing about the submodule.
        let none = self.index.with_extension("none");
        let list = ["ls-files", "--others", "-z"];
        // From the directory itself, because Git does not look into another submodule around it.
        let list = self.git_in(&self.worktree.join(path), &none, list);
        let files = paths(&list.bytes()?).into_iter();
        Ok(files.map(|file| path.join(file)).collect())
    }

    /// The files whose staged content in the submodule at `path` is not that of its `commit`.
    /// Only the index and the objects of the repository in there are used.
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
