//! Opening the pull request of a task when the user asks for it.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
#[cfg(doc)]
use crate::branch::BranchError;
use crate::branch::base_branch;
use crate::config::load_project;
use crate::event::PullRequest;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::ProjectName;
use crate::pull_request::{Plan, PullRequestError, Push, Target};
use crate::status::{self, TaskDetails};
use crate::store::EventStore;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId};

/// Keeps other requests from pushing a task until it is dropped.
pub(super) struct Pushing<'a> {
    scheduler: &'a Scheduler,
    key: (ProjectName, TaskId),
}

impl<'a> Pushing<'a> {
    pub(super) fn new(
        scheduler: &'a Scheduler,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<Self, Error> {
        let key = (project.clone(), id);
        let mut running = scheduler.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        if !running.pushing.insert(key.clone()) {
            return Err(PullRequestError::PushInProgress { id }.into());
        }
        Ok(Self { scheduler, key })
    }
}

impl Drop for Pushing<'_> {
    fn drop(&mut self) {
        if let Some(running) = self.scheduler.running().as_mut() {
            running.pushing.remove(&self.key);
        }
        // The task may have passed again meanwhile.
        self.scheduler.0.to_push.notify_one();
    }
}

impl Scheduler {
    /// Finds out what [`Scheduler::open_pull_request`] would do for a task. Asks
    /// GitHub and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, the errors of
    /// [`commit_to_push`](crate::pull_request::commit_to_push),
    /// [`BranchError::BranchNotFound`] and [`BranchError::BranchMoved`] if the branch is gone or
    /// has another commit than the one that was checked, [`Error::NoRemote`],
    /// [`Error::SeveralPushUrls`], and [`Error::NotOnGitHub`] if there is no
    /// repository to push to, [`Error::GitHubCliMissing`],
    /// [`Error::GitHubLoginMissing`], [`Error::NoAccessToRepository`], and
    /// [`Error::GitHub`] if GitHub cannot be asked, and the errors of
    /// [`config::load`](crate::config::load) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if planning panics.
    pub async fn plan_pull_request(&self, project: ProjectName, id: TaskId) -> Result<Plan, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.with_push(&project, id, |push, store, details| {
                push.plan(store, details)
            })
        })
        .await
        .expect("planning a pull request does not panic")
    }

    /// Pushes the commit of a Passed task that the gates ran on, and opens a pull
    /// request with `title` unless the branch has an open one. Returns the task and
    /// the pull request, which is recorded. The user has confirmed `target`.
    ///
    /// After an error it can be asked for again: nothing is pushed or opened twice.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::plan_pull_request`],
    /// [`PullRequestError::PushInProgress`] if the task is being pushed,
    /// [`PullRequestError::PushTargetChanged`] if the push would not go to `target`,
    /// [`PullRequestError::MissingTitle`] if the title is blank, [`PullRequestError::PushFailed`], and
    /// [`PullRequestError::PullRequestNotOpened`] if only the push was done.
    ///
    /// # Panics
    ///
    /// Panics if pushing panics.
    pub async fn open_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        target: Target,
        title: String,
        draft: bool,
    ) -> Result<(Task, PullRequest), Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let opened = {
                let _pushing = Pushing::new(&this, &project, id)?;
                this.with_push(&project, id, |push, store, details| {
                    push.open(store, details, &target, &title, draft)
                })?
            };
            this.0.pushed.notify_one();
            Ok(opened)
        })
        .await
        .expect("opening a pull request does not panic")
    }

    pub(super) fn with_push<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        work: impl FnOnce(&Push<'_>, &mut EventStore, &TaskDetails) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let repo = &registered.git_dir;
        let push = Push {
            id,
            repo,
            lock: &self.0.nook.project_lock(project),
            base: &base_branch(repo, &loaded.config)?,
            environment: &self.0.environment,
        };
        let mut store = self.open_store(project)?;
        let details = status::details(&store, &self.0.nook.task_logs(project, id), id)?;
        work(&push, &mut store, &details)
    }
}
