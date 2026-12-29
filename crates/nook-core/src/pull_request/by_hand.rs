//! Finding the pull request that has a commit which a person pushed.

use std::path::Path;

use super::PullRequestStatus;
use crate::Error;
use crate::environment::Environment;
use crate::event::{PullRequest, RecordedEvent};
use crate::github::{GitHub, repository_of};
use crate::task::Task;

/// The pull request that has `commit` of `task`, which somebody else than Nook pushed, and what is
/// left of its status, as after a push of Nook. The task comes with its events. GitHub is asked for
/// that of the branch in the repository `repo` only if the task has none yet: the open one, or one that
/// was merged with exactly `commit` into the branch that `base` returns. Without a status, GitHub is
/// asked next how it is. `None` if there is none.
///
/// # Errors
///
/// Fails if there is no repository on GitHub, if it cannot be asked, and, if one was merged with
/// `commit`, as `base` does.
pub(crate) fn opened_by_hand(
    repo: &Path,
    environment: &Environment,
    (task, events): (&Task, &[RecordedEvent]),
    commit: &str,
    base: impl Fn() -> Result<String, Error>,
) -> Result<Option<(PullRequest, Option<PullRequestStatus>)>, Error> {
    let commit = commit.to_owned();
    if let Some(known) = &task.pull_request {
        let status = task.pull_request_status.clone();
        let status = status.map(|status| status.after_push(commit.clone(), events));
        let pull_request = PullRequest {
            commit,
            ..known.clone()
        };
        return Ok(Some((pull_request, status)));
    }
    let repository = repository_of(repo)?;
    let github = GitHub {
        environment,
        repository: &repository,
    };
    let found = github.find(&task.branch, |merged| {
        Ok(merged.head.sha == commit && merged.base.name == base()?)
    })?;
    Ok(found.map(|found| (found.into_opened().with(commit), None)))
}

/// Whether the task that is so `now` has neither another verdict nor another pull request than
/// `before`, and nothing new is known about that. GitHub can have taken a while to answer.
pub(crate) fn is_as_before(now: &Task, before: &Task) -> bool {
    now.state_event == before.state_event
        && now.pull_request == before.pull_request
        && now.pull_request_status == before.pull_request_status
}
