//! Merging the pull request of a task, once the user has confirmed it, and closing it.
//!
//! GitHub is asked again before anything is shown or done, because the last answer can be a
//! minute old, and once more afterwards. What it says then closes the task or shows that its
//! pull request was closed, as if the user had done it on GitHub, see [`super::follow`].
//! Something that was done already, for example before an answer got lost, is not done again.

use super::{Pushing, Scheduler};
use crate::Error;
use crate::records::pull_request::{
    MergeMethod, MergePlan, MergeTarget, PullRequestState, kept_of_comment, no_open_pull_request,
    repository_with,
};
use crate::records::task::{Task, TaskId};
use crate::repository::github::GitHub;
use crate::repository::project::ProjectName;
use crate::system::error::describe;

impl Scheduler {
    /// Finds out what [`Scheduler::merge_pull_request`] would do for a task. Asks GitHub
    /// and changes nothing there.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if there is no pull request that Nook
    /// merges now, if GitHub cannot be asked, and as the event store does.
    pub async fn plan_merge(&self, project: ProjectName, id: TaskId) -> Result<MergePlan, Error> {
        self.blocking(move |this| {
            this.ask_about(&project, id)?;
            let target = this.merge_target_now(&project, id)?;
            let task = this.open_store(&project)?.task(id)?;
            let methods = if target.into_queue {
                Vec::new()
            } else {
                this.github(&target.repository).merge_methods()?
            };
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
    }

    /// Merges the pull request of a Passed task on GitHub with `method`, or puts it into the merge
    /// queue of its base branch, which needs none. The user has confirmed `target`.
    /// Returns the task, which is closed as merged as soon as GitHub says that it is, and
    /// nothing keeps its worktree.
    ///
    /// # Errors
    ///
    /// Fails as [`Scheduler::plan_merge`] does, if the task is being pushed, if something
    /// else than `target` would be merged, and if GitHub refuses.
    pub async fn merge_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        target: MergeTarget,
        method: Option<MergeMethod>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.ask_about(&project, id)?;
            if !this.has_ended_as(&project, id, target.number, PullRequestState::Merged)? {
                let _pushing = Pushing::new(this, &project, id)?;
                if this.merge_target_now(&project, id)? != target {
                    return Err(Error::other(format!(
                        "the pull request of task {id} is not as you confirmed it, so nothing was \
                         merged; look at it again"
                    )));
                }
                let github = this.github(&target.repository);
                let number = target.number;
                if target.into_queue {
                    github.enqueue(&target)?;
                    tracing::info!(task = %id, number, "put the pull request into the merge queue");
                } else {
                    let method = method.ok_or_else(|| Error::other("name the way of merging"))?;
                    github.merge(&target, method)?;
                    tracing::info!(task = %id, number, "merged the pull request");
                }
            }
            this.after_the_end(&project, id)
        })
        .await
    }

    /// Closes the pull request `number` of a task on GitHub without a merge, after `reason`
    /// was written there as a comment. Returns the task, whose verdict, branch, and worktree
    /// stay.
    ///
    /// # Errors
    ///
    /// Fails if the task has no open pull request or `number` is not that of the task, if
    /// the task is being pushed, if GitHub refuses, and if GitHub cannot be asked.
    pub async fn close_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        number: u64,
        reason: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.ask_about(&project, id)?;
            if !this.has_ended_as(&project, id, number, PullRequestState::Closed)? {
                let _pushing = Pushing::new(this, &project, id)?;
                let task = this.open_store(&project)?.task(id)?;
                let pull_request = task.pull_request_to_close()?;
                let repository = repository_with(pull_request)
                    .filter(|_| pull_request.number == number)
                    .ok_or_else(|| no_open_pull_request(id))?;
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
        let task = self.open_store(project)?.task(id)?;
        let is_the_one = task.pull_request.is_some_and(|open| open.number == number);
        let status = task.pull_request_status;
        Ok(is_the_one && status.is_some_and(|status| status.state == state))
    }

    fn github<'a>(&'a self, repository: &'a str) -> GitHub<'a> {
        GitHub {
            environment: &self.0.environment,
            repository,
        }
    }
}
