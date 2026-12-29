//! Whether a merged pull request has all of its task, and nothing that the task does not have anymore.

use std::path::Path;

use crate::Error;
use crate::bases::is_ancestor;
use crate::event::PullRequest;

/// Whether `pull_request`, which was merged with the last commit `merged`, has the `commit` of its
/// task: Nook knows that it was pushed there, or what was merged has it, whoever pushed that. This is
/// the only place that decides that.
///
/// Only recorded commits count, and not where the branch is: people tidy up after a merge, for example
/// with a reset to the base branch.
///
/// # Errors
///
/// Fails if the pull request had more of the task: a person moved the branch back, and the gates ran
/// on that. Nook never forces a push, so what they took out was probably merged. Fails too if Git
/// cannot tell, for example because the repository `repo` does not have `merged`.
pub(crate) fn was_merged_with(
    repo: &Path,
    pull_request: &PullRequest,
    merged: &str,
    commit: &str,
) -> Result<bool, Error> {
    let pushed = &pull_request.commit;
    if pushed == commit {
        return Ok(true);
    }
    let has = |ancestor, of| is_ancestor(repo, ancestor, of);
    let has = |ancestor, of| has(ancestor, of).map_err(|error| unknown(pull_request, error));
    if !has(commit, merged)? {
        return Ok(false);
    }
    if has(commit, pushed)? {
        return Err(Error::MergedWithMore {
            number: pull_request.number,
            commit: pushed.clone(),
        });
    }
    Ok(true)
}

/// `error`, because of which nobody knows whether `pull_request` was merged with all of its task.
pub(crate) fn unknown(pull_request: &PullRequest, error: Error) -> Error {
    Error::MergeUnknown {
        number: pull_request.number,
        source: error.into(),
    }
}
