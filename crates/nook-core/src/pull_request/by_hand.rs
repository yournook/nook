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
/// the open one of the branch in the repository `repo` only if the task has none yet. `None` if there
/// is none.
///
/// # Errors
///
/// Fails if there is no repository on GitHub, or if it cannot be asked.
pub(crate) fn opened_by_hand(
    repo: &Path,
    environment: &Environment,
    (task, events): (&Task, &[RecordedEvent]),
    commit: &str,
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
    let open = github.find(&task.branch)?;
    Ok(open.map(|open| {
        let pull_request = PullRequest {
            number: open.number,
            url: open.html_url,
            title: open.title,
            commit,
        };
        (pull_request, None)
    }))
}
