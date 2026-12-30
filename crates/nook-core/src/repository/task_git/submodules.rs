//! Staging which commit is checked out in each submodule, without looking into it.
//!
//! `git add` runs Git in each submodule that has a repository, with the settings of that
//! submodule, which an agent can write, and which can name programs. It has no option against
//! that. It does not do so for a file in whose place there is a repository now: then it only reads
//! which commit is checked out there, and stages that. So the index gets a file in the place of
//! each such submodule first. Everything else is left to Git, such as what is outside a sparse
//! checkout or behind a link.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{GITLINK, TaskGit, gitlinks, known_path};
use crate::Error;
use crate::system::files::file_error;

/// The mode of an entry that is a file.
const FILE: &str = "100644";

/// A submodule that is a file in the index for now.
#[derive(Debug)]
pub(super) struct Hidden {
    pub(super) path: PathBuf,
    /// The commit that the index had for it.
    commit: String,
}

impl Hidden {
    /// What `git update-index --cacheinfo` takes to give it the `mode`.
    fn entry(&self, mode: &str) -> String {
        format!("{mode},{},{}", self.commit, self.path.display())
    }
}

impl TaskGit {
    /// Puts a file in the index in the place of each submodule into which `git add` would look.
    /// [`show_submodules`](Self::show_submodules) is for after it.
    pub(super) fn hide_submodules(&self) -> Result<Vec<Hidden>, Error> {
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        let mut hidden = Vec::new();
        for (path, commit) in gitlinks(&entries) {
            let path = known_path(path)?;
            let has_repository = |dir: PathBuf| fs::symlink_metadata(dir.join(".git")).is_ok();
            if self.directory_at(path)?.is_some_and(has_repository) {
                hidden.push(Hidden {
                    path: path.to_path_buf(),
                    commit: commit.to_owned(),
                });
            }
        }
        self.set_entries(hidden.iter().map(|submodule| submodule.entry(FILE)))?;
        Ok(hidden)
    }

    /// Makes those of the `hidden` submodules submodules again that `git add` did not stage:
    ///
    /// - One outside the sparse checkout, or in which no commit is checked out, gets its commit
    ///   back. Git takes the second for deleted.
    /// - One that Git left out because a setting such as `submodule.<name>.ignore` says so gets the
    ///   commit that is checked out. The checks compare it too, whatever the settings say.
    pub(super) fn show_submodules(&self, hidden: &[Hidden]) -> Result<(), Error> {
        if hidden.is_empty() {
            return Ok(());
        }
        let entries = self.git(["ls-files", "--stage", "-z"]).text()?;
        let mut left = Vec::new();
        for submodule in hidden {
            let path = submodule.path.to_str();
            let mut staged = entries.split_terminator('\0');
            let staged = staged.find_map(|entry| {
                let (fields, at) = entry.split_once('\t')?;
                (Some(at) == path).then_some(fields)
            });
            let as_hidden = format!("{FILE} {} ", submodule.commit);
            let is_left_out = match staged {
                Some(fields) if fields.starts_with(&as_hidden) => {
                    self.is_in_sparse_checkout(&self.index, &submodule.path)?
                }
                Some(_) => continue,
                None => false,
            };
            let checked_out = if is_left_out {
                // If its repository is broken, the comparison with the commit says so.
                self.checked_out_in(&submodule.path).ok().flatten()
            } else {
                None
            };
            let commit = checked_out.unwrap_or_else(|| submodule.commit.clone());
            let path = submodule.path.clone();
            left.push(Hidden { path, commit }.entry(GITLINK));
        }
        self.set_entries(left)
    }

    /// Whether `git add` would stage a change of the file at `path` in `index`, because it is not
    /// outside a sparse checkout. `git rm` goes by the same rule, and changes nothing here.
    pub(super) fn is_in_sparse_checkout(&self, index: &Path, path: &Path) -> Result<bool, Error> {
        let remove = ["--literal-pathspecs", "rm", "--dry-run", "--cached"];
        let remove = self.git_in(&self.worktree, index, remove);
        let remove = remove.args(["--force", "--quiet", "--"]);
        // It ends with 1 if everything that it should remove is outside.
        remove.args([path]).succeeds()
    }

    fn set_entries(&self, entries: impl IntoIterator<Item = String>) -> Result<(), Error> {
        let mut entries = entries.into_iter().peekable();
        if entries.peek().is_none() {
            return Ok(());
        }
        let entries = entries.flat_map(|entry| ["--cacheinfo".to_owned(), entry]);
        self.git(["update-index", "--add"]).args(entries).run()
    }

    /// The directory at `path`, relative to the worktree. `None` if there is none, also if it or a
    /// part of the path is a link. Git does not follow one either.
    pub(super) fn directory_at(&self, path: &Path) -> Result<Option<PathBuf>, Error> {
        let mut dir = self.worktree.clone();
        for name in path {
            dir.push(name);
            match fs::symlink_metadata(&dir) {
                Ok(found) if found.is_dir() => {}
                Ok(_) => return Ok(None),
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(file_error(&dir, &error)),
            }
        }
        Ok(Some(dir))
    }
}

#[cfg(test)]
mod tests;
