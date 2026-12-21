//! Cleaning and dropping a task.

use tokio::task::spawn_blocking;

use super::{QueuePause, Scheduler};
use crate::Error;
use crate::branch::base_branch;
use crate::config::load_project;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::ProjectName;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;
#[cfg(doc)]
use crate::task_git::TaskGitError;
#[cfg(doc)]
use crate::worktree::WorktreeError;
use crate::worktree::{self, Cleaned, Dropped};

impl Scheduler {
    /// Cleans a task as [`worktree::clean`] does: removes the worktree of a
    /// finished one, and its branch if that is merged into the base branch of
    /// the project, and cancels a queued one. One that is queued for a retry is
    /// cancelled and loses its worktree too. No queued task of the project starts
    /// until this is over.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project, and the
    /// errors of [`config::load`](crate::config::load) and [`worktree::clean`].
    ///
    /// # Panics
    ///
    /// Panics if cleaning the task panics.
    pub async fn clean(&self, project: ProjectName, id: TaskId) -> Result<Cleaned, Error> {
        let this = self.clone();
        spawn_blocking(move || this.clean_now(&project, id))
            .await
            .expect("cleaning a task does not panic")
    }

    fn clean_now(&self, project: &ProjectName, id: TaskId) -> Result<Cleaned, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let base = base_branch(&registered.git_dir, &loaded.config)?;
        let mut store = self.open_store(project)?;
        let lock = self.0.nook.project_lock(project);
        let cleaned = {
            // `running` is not locked meanwhile, because git may take long.
            let _pause = QueuePause::new(self, project);
            worktree::clean(&mut store, &lock, &registered.git_dir, id, &base)
        };
        self.after_closing(project);
        cleaned
    }

    /// Gives up a task that is queued or has ended, with a `note` of the user on
    /// why. Its worktree is removed, and its branch and logs are kept. What is not
    /// committed in the worktree is committed to the branch first, except for
    /// ignored files. No queued task of the project starts until this is over.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`WorktreeError::NotDroppable`] if the task is active or closed,
    /// [`WorktreeError::CopiesEdited`] if a file that nook copied into the worktree was
    /// edited, [`TaskGitError::WorktreeGone`] or [`TaskGitError::NotOnTaskBranch`] if the worktree
    /// is not one of the repository or is on another branch, and the errors of
    /// committing, of [`config::load`](crate::config::load), and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if dropping the task panics.
    pub async fn drop_task(
        &self,
        project: ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Dropped, Error> {
        let this = self.clone();
        spawn_blocking(move || this.drop_now(&project, id, note))
            .await
            .expect("dropping a task does not panic")
    }

    fn drop_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Dropped, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let base = base_branch(&registered.git_dir, &loaded.config)?;
        let mut store = self.open_store(project)?;
        let place = worktree::Place {
            lock: &self.0.nook.project_lock(project),
            repo: &registered.git_dir,
            index: self.0.nook.task_index(project, id),
            loaded: &loaded,
            base: &base,
        };
        let note = note.filter(|note| !note.trim().is_empty());
        let dropped = {
            let _pause = QueuePause::new(self, project);
            if store.task(id)?.state.is_finished() {
                self.wait_until_over(project, id)?;
            }
            worktree::drop_task(&mut store, &place, id, note)
        };
        self.after_closing(project);
        dropped
    }
}
