//! Cleaning and dropping a task.

use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{Pushing, QueuePause, Scheduler};
use crate::Error;
use crate::config::{LoadedConfig, load_project};
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::worktree::{self, DropOutcome, Ended, Outcome, Teardown};

/// How long the user waits for the end of a push before the answer is that it goes on. A
/// push that fails at once, for example because there is no remote, does not refuse anything.
const PUSH_PATIENCE: Duration = Duration::from_secs(3);

/// How often is looked whether the push is over.
const PUSH_POLL: Duration = Duration::from_millis(20);

impl Scheduler {
    /// Cleans a task as [`worktree::clean`] does: removes the worktree of a
    /// finished one, and its branch if that is merged into the base branch of
    /// the project, and cancels a queued one. One that is queued for a retry is
    /// cancelled and loses its worktree too. No queued task of the project starts
    /// until this is over.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if the task is being pushed, and as
    /// [`config::load`](crate::config::load) and [`worktree::clean`] do.
    pub async fn clean(&self, project: ProjectName, id: TaskId) -> Result<Ended<Outcome>, Error> {
        self.blocking(move |this| this.clean_now(&project, id))
            .await
    }

    fn clean_now(&self, project: &ProjectName, id: TaskId) -> Result<Ended<Outcome>, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let base = loaded.base_branch();
        let mut store = self.open_store(project)?;
        let _pushing = self.keep_from_pushing(&store, project, &store.task(id)?)?;
        let lock = self.0.nook.project_lock(project);
        let teardown = self.teardown(project, id, &loaded);
        let cleaned = {
            // `running` is not locked meanwhile, because git and the teardown may take long.
            let _pause = QueuePause::new(self, project);
            let repo = &registered.git_dir;
            let index = self.0.nook.task_index(project, id);
            worktree::clean(&mut store, &lock, repo, index, id, base, Some(&teardown))
        };
        self.after_closing(project, cleaned.is_ok());
        cleaned
    }

    /// What happens before the worktree of task `id` goes, with the settings `loaded`.
    pub(super) fn teardown<'a>(
        &'a self,
        project: &'a ProjectName,
        id: TaskId,
        loaded: &LoadedConfig,
    ) -> Teardown<'a> {
        Teardown {
            nook: &self.0.nook,
            supervisor: &self.0.supervisor,
            project,
            config: loaded.config.teardown.clone(),
            environment: self.0.environment.with_overrides(&loaded.config.env),
            logs: self.0.nook.task_logs(project, id),
        }
    }

    /// Gives up a task that is queued or has ended, with a `note` of the user on
    /// why. Its worktree is removed, and its branch and logs are kept. What is not
    /// committed in the worktree is committed to the branch first, except for
    /// ignored files. No queued task of the project starts until this is over.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task is being pushed, if it is active or closed, if a file that nook copied into
    /// the worktree was edited, if the worktree is not one of the repository or is on
    /// another branch, if the changes cannot be committed, and as
    /// [`config::load`](crate::config::load) and the event store do.
    pub async fn drop_task(
        &self,
        project: ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Ended<DropOutcome>, Error> {
        let note = note.filter(|note| !note.trim().is_empty());
        self.blocking(move |this| {
            this.drop_with(&project, id, |store, place| {
                worktree::drop_task(store, place, id, note)
            })
        })
        .await
    }

    /// Drops the task `id` with `drop`, once its last run is over, and while it is not pushed and
    /// no queued task of the project starts.
    pub(super) fn drop_with<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        drop: impl FnOnce(&mut EventStore, &worktree::Place<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        let _pushing = self.keep_from_pushing(&store, project, &store.task(id)?)?;
        let place = worktree::Place {
            lock: &self.0.nook.project_lock(project),
            repo: &registered.git_dir,
            index: self.0.nook.task_index(project, id),
            loaded: &loaded,
            teardown: self.teardown(project, id, &loaded),
        };
        let dropped = {
            let _pause = QueuePause::new(self, project);
            if store.task(id)?.state.is_finished() {
                self.wait_until_over(project, id)?;
            }
            drop(&mut store, &place)
        };
        let is_closed = store.task(id).is_ok_and(|task| task.state.is_closed());
        self.after_closing(project, is_closed);
        dropped
    }

    /// Keeps task `id` from being pushed, or else Nook would open a pull request for a
    /// closed task and never follow it. Refuses too if the task has another pull request
    /// than `seen` once a push is over, because the user has not seen that.
    pub(super) fn keep_from_pushing(
        &self,
        store: &EventStore,
        project: &ProjectName,
        seen: &Task,
    ) -> Result<Pushing<'_>, Error> {
        let id = seen.id;
        let deadline = Instant::now() + PUSH_PATIENCE;
        loop {
            match Pushing::new(self, project, id) {
                Ok(pushing) if store.task(id)?.pull_request == seen.pull_request => {
                    return Ok(pushing);
                }
                Ok(_) => return Err(Error::PushInProgress { id }),
                Err(Error::PushInProgress { .. }) if Instant::now() < deadline => {
                    sleep(PUSH_POLL);
                }
                Err(error) => return Err(error),
            }
        }
    }
}
