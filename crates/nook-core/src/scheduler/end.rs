//! Merging the pull request of a task, once the user has confirmed it, and closing it.
//!
//! GitHub is asked again before anything is shown or done, because the last answer can be a
//! minute old, and once more afterwards. What it says then closes the task or shows that its
//! pull request was closed, as if the user had done it on GitHub, see [`super::follow`].
//! Something that was done already, for example before an answer got lost, is not done again.

use tokio::task::spawn_blocking;

use super::{Pushing, Scheduler};
use crate::Error;
use crate::error::describe;
use crate::event::current_run;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::ProjectName;
use crate::pull_request::{
    GitHub, MergeMethod, MergePlan, MergeTarget, PullRequestError, PullRequestState,
    kept_of_comment, merge_target, repository_with,
};
use crate::subscription::TaskOverview;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId};

impl Scheduler {
    /// Finds out what [`Scheduler::merge_pull_request`] would do for a task. Asks GitHub
    /// and changes nothing there.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`PullRequestError::NoOpenPullRequest`],
    /// [`PullRequestError::OtherCommits`], and
    /// [`PullRequestError::NotMergeable`] if there is nothing that Nook merges now,
    /// [`Error::GitHubCliMissing`], [`Error::GitHubLoginMissing`],
    /// [`Error::NoAccessToRepository`], and [`Error::GitHub`] if GitHub cannot be asked, and
    /// the errors of the event store.
    ///
    /// # Panics
    ///
    /// Panics if planning panics.
    pub async fn plan_merge(&self, project: ProjectName, id: TaskId) -> Result<MergePlan, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.ask_about(&project, id)?;
            let task = this.overview(&project, id)?;
            let target = merge_target(&task)?;
            let methods = this.github(&target.repository).merge_methods()?;
            let title = task.pull_request.map(|pull_request| pull_request.title);
            let status = task.pull_request_status;
            let (checks, reviews) = status.map_or_else(Default::default, |status| {
                (status.checks.len(), status.reviews)
            });
            Ok(MergePlan {
                target,
                title: title.unwrap_or_default(),
                checks,
                reviews,
                methods,
            })
        })
        .await
        .expect("planning a merge does not panic")
    }

    /// Merges the pull request of a Passed task on GitHub. The user has confirmed `target`.
    /// Returns the task, which is closed as merged as soon as GitHub says that it is, and
    /// nothing keeps its worktree.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::plan_merge`], [`PullRequestError::PushInProgress`] if the
    /// task is being pushed, [`PullRequestError::MergeTargetChanged`] if something else than `target`
    /// would be merged, and [`PullRequestError::PullRequestNotEnded`] if GitHub refuses.
    ///
    /// # Panics
    ///
    /// Panics if merging panics.
    pub async fn merge_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        target: MergeTarget,
        method: MergeMethod,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.ask_about(&project, id)?;
            if !this.has_ended_as(&project, id, target.number, PullRequestState::Merged)? {
                let _pushing = Pushing::new(&this, &project, id)?;
                if merge_target(&this.overview(&project, id)?)? != target {
                    return Err(PullRequestError::MergeTargetChanged { id }.into());
                }
                this.github(&target.repository).merge(&target, method)?;
                tracing::info!(task = %id, number = target.number, "merged the pull request");
            }
            this.after_the_end(&project, id)
        })
        .await
        .expect("merging a pull request does not panic")
    }

    /// Closes the pull request `number` of a task on GitHub without a merge, after `reason`
    /// was written there as a comment. Returns the task, whose verdict, branch, and worktree
    /// stay.
    ///
    /// # Errors
    ///
    /// Returns [`PullRequestError::NoOpenPullRequest`] if the task has none or `number` is not that
    /// of the task, [`PullRequestError::PushInProgress`] if the task is being pushed,
    /// [`PullRequestError::PullRequestNotEnded`] if GitHub refuses, and the errors of
    /// [`Scheduler::plan_merge`] about asking GitHub.
    ///
    /// # Panics
    ///
    /// Panics if closing panics.
    pub async fn close_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        number: u64,
        reason: Option<String>,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.ask_about(&project, id)?;
            if !this.has_ended_as(&project, id, number, PullRequestState::Closed)? {
                let _pushing = Pushing::new(&this, &project, id)?;
                let task = this.overview(&project, id)?;
                let pull_request = task.pull_request_to_close()?;
                let repository = repository_with(pull_request)
                    .filter(|_| pull_request.number == number)
                    .ok_or(PullRequestError::NoOpenPullRequest { id })?;
                let github = this.github(&repository);
                // An earlier try may have written it before it failed.
                let status = task.pull_request_status.iter();
                let mut comments = status.flat_map(|status| &status.comments);
                if let Some(reason) = reason {
                    let kept = kept_of_comment(&reason);
                    if !comments.any(|known| known.path.is_none() && known.body == kept) {
                        github.comment(number, &reason)?;
                    }
                }
                github.close(number)?;
                tracing::info!(task = %id, number, "closed the pull request without a merge");
            }
            this.after_the_end(&project, id)
        })
        .await
        .expect("closing a pull request does not panic")
    }

    /// Asks GitHub what became of the pull request, and returns the task as it is then.
    /// What was done stays done if GitHub does not answer. It is then asked again later.
    fn after_the_end(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        if let Err(error) = self.ask_about(project, id) {
            tracing::warn!(
                task = %id,
                error = describe(&error),
                "could not ask GitHub what became of the pull request"
            );
        }
        self.0.pushed.notify_one();
        self.open_store(project)?.task(id)
    }

    /// Whether GitHub said that the pull request `number` of the task is in `state`.
    fn has_ended_as(
        &self,
        project: &ProjectName,
        id: TaskId,
        number: u64,
        state: PullRequestState,
    ) -> Result<bool, Error> {
        let task = self.overview(project, id)?;
        let is_the_one = task.pull_request.is_some_and(|open| open.number == number);
        let status = task.pull_request_status;
        Ok(is_the_one && status.is_some_and(|status| status.state == state))
    }

    fn overview(&self, project: &ProjectName, id: TaskId) -> Result<TaskOverview, Error> {
        let store = self.open_store(project)?;
        let task = store.task(id)?;
        Ok(TaskOverview::new(task, current_run(&store.events(id)?)))
    }

    fn github<'a>(&'a self, repository: &'a str) -> GitHub<'a> {
        GitHub {
            environment: &self.0.environment,
            repository,
        }
    }
}
