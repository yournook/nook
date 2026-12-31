//! Cleaning and dropping a task.

use std::sync::atomic::AtomicBool;
use std::thread::sleep;
use std::time::{Duration, Instant};

use super::{Pushing, QueuePause, Scheduler};
use crate::Error;
use crate::records::config::{LoadedConfig, load_project};
use crate::records::pull_request::PullRequestState;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::project::ProjectName;
use crate::run::worktree::{self, DropOutcome, Ended, Outcome, Teardown, is_on_another_branch};

/// How long the user waits for the end of a push before the answer is that it goes on. A
/// push that fails at once, for example because there is no remote, does not refuse anything.
const PUSH_PATIENCE: Duration = Duration::from_secs(3);

/// How often is looked whether the push is over.
const PUSH_POLL: Duration = Duration::from_millis(20);

impl Scheduler {
    /// Closes a task as Merged if its pull request was merged with all that it has, as Nook does by
    /// itself. If that fails, Nook tries it again soon. Otherwise it
    /// cleans the task as [`worktree::clean`] does: removes the worktree of a
    /// finished one, and its branch if that is merged into the base branch of
    /// the project, and cancels a queued one. One that is queued for a retry is
    /// cancelled and loses its worktree too. No queued task of the project starts
    /// until this is over.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if the task is being pushed, and as
    /// [`config::load`](crate::records::config::load) and [`worktree::clean`] do.
    pub async fn clean(&self, project: ProjectName, id: TaskId) -> Result<Ended<Outcome>, Error> {
        self.blocking(move |this| {
            let cleaned = this.clean_now(&project, id);
            if cleaned.is_err() {
                this.close_soon(&project, id);
            }
            cleaned
        })
        .await
    }

    fn clean_now(&self, project: &ProjectName, id: TaskId) -> Result<Ended<Outcome>, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let base = loaded.base_branch();
        let mut store = self.open_store(project)?;
        // Nook may be closing it just now.
        let pushing = self.keep_from_pushing(&store, project, &store.task(id)?)?;
        let task = store.task(id)?;
        let status = task.pull_request_status.as_ref();
        // Otherwise the tasks that need this one would wait for ever for its merge.
        if let Some(status) = status.filter(|status| status.state == PullRequestState::Merged)
            && let Some(pull_request) = &task.pull_request
        {
            match self.close_merged(&pushing, project, id, pull_request, &status.commit, None) {
                Ok(Some(closed)) => return Ok(closed),
                Ok(None) => {}
                // The person was told what was merged, and closes the task all the same. Before that,
                // the clean fails with it, because the task would be Cleaned for good.
                Err(error @ Error::MergedWithMore { .. })
                    if self.why_not_closed(project, &task) == Some((&error).into()) => {}
                // Somebody switched the worktree. Then a clean closes the task and leaves it alone.
                // After any other error, also of an earlier try that removed the worktree, the task
                // would be Cleaned for good because of something that may pass.
                Err(error) => {
                    if !is_on_another_branch(&registered.git_dir, &task).unwrap_or(false) {
                        return Err(error);
                    }
                }
            }
        }
        let lock = self.0.nook.project_lock(project);
        // `running` is not locked meanwhile, because git and the teardown may take long.
        let cleaned = self.closing(project, id, &loaded, |teardown| {
            let repo = &registered.git_dir;
            let index = self.0.nook.task_index(project, id);
            worktree::clean(&mut store, &lock, repo, index, id, base, Some(&teardown))
        });
        self.after_closing(project, cleaned.is_ok());
        cleaned
    }

    /// Does `close`, which closes task `id` with the teardown that it gets, for which the settings
    /// are `loaded`, or refuses to. No queued task of the project starts meanwhile.
    pub(super) fn closing<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        loaded: &LoadedConfig,
        close: impl FnOnce(Teardown<'_>) -> T,
    ) -> T {
        let _pause = QueuePause::new(self, project);
        close(Teardown {
            nook: &self.0.nook,
            supervisor: &self.0.supervisor,
            project,
            config: loaded.config.teardown.clone(),
            environment: self.0.environment.with_overrides(&loaded.config.env),
            logs: self.0.nook.task_logs(project, id),
            is_empty: AtomicBool::new(false),
        })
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
    /// [`config::load`](crate::records::config::load) and the event store do.
    pub async fn drop_task(
        &self,
        project: ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Ended<DropOutcome>, Error> {
        self.blocking(move |this| this.drop_now(&project, id, note))
            .await
    }

    fn drop_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Ended<DropOutcome>, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        let _pushing = self.keep_from_pushing(&store, project, &store.task(id)?)?;
        let note = note.filter(|note| !note.trim().is_empty());
        let dropped = self.closing(project, id, &loaded, |teardown| {
            let place = worktree::Place {
                lock: &self.0.nook.project_lock(project),
                repo: &registered.git_dir,
                index: self.0.nook.task_index(project, id),
                loaded: &loaded,
                teardown,
            };
            if store.task(id)?.state.is_finished() {
                self.wait_until_over(project, id)?;
            }
            worktree::drop_task(&mut store, &place, id, note)
        });
        self.after_closing(project, dropped.is_ok());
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
