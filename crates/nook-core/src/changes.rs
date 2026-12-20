//! Counting what an interactive agent has changed so far, while it runs.
//!
//! The worktree is compared with the same commit as at the end, see [`crate::bases`],
//! through an index of its own, so nothing in the worktree, its index, or the branch is
//! touched.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::bases::Bases;
use crate::prepared;
use crate::retry::{Found, History};
use crate::task::Task;
use crate::task_git::TaskGit;

/// The worktree of one run. It is kept between two counts, because the index knows
/// then which files did not change.
#[derive(Debug)]
pub(crate) struct Changes {
    git: TaskGit,
    /// The commit that the task branch started at.
    base_commit: String,
    bases: Bases,
    /// What nook put in the worktree, which is not a change.
    prepared: Vec<PathBuf>,
}

impl Changes {
    /// `history` is that of `task`, `repo` any path inside the repository, and
    /// `index` a file that nothing else uses.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`History::find_worktree`], with `base` as there, and
    /// [`Error::WorktreeGone`] if the worktree was never created.
    pub(crate) fn open(
        task: &Task,
        history: &History,
        repo: &Path,
        base: &str,
        index: PathBuf,
    ) -> Result<Self, Error> {
        let base_commit = match &history.base_commit {
            Some(commit) => commit.clone(),
            None => match history.find_worktree(repo, task, index.clone(), base)? {
                Found::Worktree { base_commit } => base_commit,
                Found::Nothing | Found::Branch { .. } => {
                    return Err(Error::WorktreeGone {
                        id: task.id,
                        path: task.worktree.clone(),
                    });
                }
            },
        };
        let placed = history.placed.iter();
        Ok(Self {
            git: TaskGit::reopen(task.id, repo, &task.worktree, index)?,
            base_commit,
            bases: history.bases.clone(),
            prepared: placed.flat_map(prepared::placed_paths).collect(),
        })
    }

    /// The number of files that were added, changed, or deleted. Ignored ones do
    /// not count.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Git`] if git fails.
    pub(crate) fn count(&self) -> Result<u64, Error> {
        let base_commit = self.bases.merged(&self.git, &self.base_commit)?;
        self.git.read(&base_commit)?;
        let paths = self.git.paths_that_differ(&base_commit)?;
        let is_prepared = |path: &str| {
            let mut prepared = self.prepared.iter();
            prepared.any(|entry| Path::new(path).starts_with(entry))
        };
        let changed = paths.iter().filter(|path| !is_prepared(path));
        Ok(changed.count() as u64)
    }
}
