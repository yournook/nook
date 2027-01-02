//! Merging the pull request of a task, once the user has confirmed it, and closing it.
//!
//! GitHub is asked again before anything is shown or done, because the last answer can be a minute
//! old, and once more afterwards. Something that was done already, for example before an answer got
//! lost, is not done again.

use nook_protocol::event::MergeFailed;

use super::{Pushing, Scheduler};
use crate::Error;
use crate::records::pull_request::{
    MergeMethod, MergePlan, MergeTarget, PullRequestState, kept_of_comment, no_open_pull_request,
    repository_with,
};
use crate::records::task::{Seen, Task, TaskId};
use crate::repository::github::GitHub;
use crate::repository::project::ProjectName;
use crate::system::error::describe;

impl Scheduler {
    /// Asks GitHub and changes nothing there.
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

    /// Merges the pull request, or puts it into the merge queue of its base branch, which needs no
    /// `method`. The user has confirmed `target`. The task is closed as merged as soon as GitHub
    /// says that it is, and nothing keeps its worktree.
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
                this.take_over_merge(&project, id, &target)?;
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

    /// Nook can have asked for the merge before, without an answer. GitHub has not done that, as it
    /// said just now.
    fn take_over_merge(
        &self,
        project: &ProjectName,
        id: TaskId,
        target: &MergeTarget,
    ) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        if !store.task(id)?.has_begun_to_merge() {
            return Ok(());
        }
        let failed = MergeFailed {
            commit: target.commit.clone(),
            detail: "a person merges it now".to_owned(),
            was_held: false,
        };
        store.record_merge_failed(id, failed)
    }

    /// Closes the pull request without a merge, after `reason` was written there as a comment. The
    /// verdict, the branch, and the worktree of the task stay.
    pub async fn close_pull_request(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        number: u64,
        reason: Option<String>,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        self.blocking(move |this| {
            seen.ensure_still(&this.open_store(&project)?.task(id)?)?;
            this.ask_about(&project, id)?;
            if !this.has_ended_as(&project, id, number, PullRequestState::Closed)? {
                let _pushing = Pushing::new(this, &project, id)?;
                // GitHub can take a while to answer.
                let task = this.open_store(&project)?.task(id)?;
                seen.ensure_still(&task)?;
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
                // The comment takes a while too.
                seen.ensure_still(&this.open_store(&project)?.task(id)?)?;
                github.close(number)?;
                tracing::info!(task = %id, number, "closed the pull request without a merge");
            }
            this.after_the_end(&project, id)
        })
        .await
    }

    /// If GitHub does not answer, what was done stays done, and GitHub is asked again later.
    pub(super) fn after_the_end(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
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

    pub(super) fn github<'a>(&'a self, repository: &'a str) -> GitHub<'a> {
        GitHub {
            environment: &self.0.environment,
            repository,
        }
    }
}
