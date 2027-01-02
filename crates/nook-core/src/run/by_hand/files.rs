//! Whether the files of a worktree are still as the last step of the task left them. Git says that
//! of commits, and nothing says it of what is not committed.
//!
//! Git makes a tree of the files, like that of the commit that Nook would make, and Nook keeps its
//! hash until the next step has ended. This reads every file, so it is done only for a task that
//! Nook may merge by itself: what no agent wrote in a run of Nook is merged by a person, see
//! `docs/task-model.md#what-nook-merges-by-itself`.

use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::Error;
use crate::records::config::Worktree;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use crate::system::private;

/// Where the files of a task are, and what is known about them.
#[derive(Debug, Clone, Copy)]
pub struct FilesAt<'a> {
    pub nook: &'a NookDir,
    pub project: &'a ProjectName,
    /// The Git directory.
    pub repo: &'a Path,
    /// For a worktree that no run has prepared yet.
    pub config: &'a Worktree,
}

impl FilesAt<'_> {
    /// `None` if nobody has to know it.
    pub(crate) fn files(&self, task: &Task, history: &History) -> Option<Files> {
        let (nook, project, id) = (self.nook, self.project, task.id);
        let config = history.worktree().unwrap_or(self.config);
        task.asks_nook_to_merge().then(|| Files {
            id,
            repo: self.repo.to_owned(),
            worktree: task.worktree.clone(),
            left_out: LeftOut::new(config, history.placed.as_ref()),
            index: nook.files_index(project, id),
            objects: nook.files_objects(project, id),
            left: nook.files_left(project, id),
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Files {
    id: TaskId,
    repo: PathBuf,
    worktree: PathBuf,
    left_out: LeftOut,
    index: PathBuf,
    objects: PathBuf,
    /// The file that has the hash.
    left: PathBuf,
}

impl Files {
    /// The tree of the files now. Ignored ones and what Nook leaves out of a commit are not in it.
    pub(crate) fn now(&self) -> Result<String, Error> {
        let index = self.index.clone();
        let mut git = TaskGit::reopen_as_it_is(self.id, &self.repo, &self.worktree, index)?;
        let tree = git.keep_files(self.objects.clone(), &self.left_out, None);
        // Only the hash counts.
        drop(git);
        let _ = fs::remove_file(&self.index);
        tree
    }

    /// Without a `tree`, nobody knows what the last step left.
    pub(crate) fn keep(&self, tree: Result<String, Error>) {
        let kept = tree.and_then(|tree| {
            let failed = |error| Error::failed("could not keep the hash of the files", error);
            private::replace(&self.left, tree.as_bytes()).map_err(failed)
        });
        if let Err(error) = kept {
            let error = describe(&error);
            tracing::warn!(task = %self.id, error, "nobody will know who changed the files");
            let _ = fs::remove_file(&self.left);
        }
    }

    /// What is there now is from Nook itself.
    pub(crate) fn note(&self) {
        self.keep(self.now());
    }

    /// Says no if nobody can tell.
    pub(crate) fn are_as_left(&self) -> bool {
        let left = fs::read_to_string(&self.left);
        let compared = match left {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err("nothing says how the last step left them".to_owned())
            }
            Err(error) => Err(error.to_string()),
            Ok(left) => self
                .now()
                .map(|now| now == left)
                .map_err(|error| describe(&error)),
        };
        match compared {
            Ok(are_same) => {
                if !are_same {
                    tracing::info!(task = %self.id, "somebody changed the files of the task");
                }
                are_same
            }
            Err(error) => {
                tracing::warn!(task = %self.id, error, "could not compare the files of the task");
                false
            }
        }
    }
}
