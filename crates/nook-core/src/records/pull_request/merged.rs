//! Whether a merged pull request has all of its task.

use std::path::Path;

use nook_protocol::event::PullRequest;

use crate::Error;
use crate::repository::bases::{has_commit, is_ancestor};

/// `merged` is the last commit of the pull request. It has the `commit` of the task if Nook knows
/// that it was pushed there, or if what was merged has it, whoever pushed that. This is the only
/// place that decides that.
///
/// Only recorded commits count, and not where the branch is: people tidy up after a merge, for
/// example with a reset to the base branch.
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
    // The repository has `merged` with its history here. So a commit that it lacks, because Git
    // pruned it after a forced push, was not merged.
    let is_there = has_commit(repo, pushed).map_err(|error| unknown(pull_request, error))?;
    if is_there && has(pushed, merged)? && has(commit, pushed)? {
        return Err(Error::MergedWithMore {
            number: pull_request.number,
            commit: pushed.clone(),
        });
    }
    Ok(true)
}

pub(crate) fn unknown(pull_request: &PullRequest, error: Error) -> Error {
    Error::MergeUnknown {
        number: pull_request.number,
        source: error.into(),
    }
}
