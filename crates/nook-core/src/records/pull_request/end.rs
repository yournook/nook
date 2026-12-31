//! Merging the pull request of a task, or closing it without a merge.
//!
//! Nook does neither on its own. The user confirms a [`MergeTarget`], and GitHub gets the
//! commit in it, so that it refuses to merge a branch that has moved meanwhile. If the base branch
//! has a merge queue, the pull request goes into that, and never past it.

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;
use strum::VariantArray as _;

use super::{PullRequestStatus, repository_with};
use crate::Error;
use crate::records::task::Task;
use crate::repository::github::GitHub;

pub use nook_protocol::pull_request::end::*;

/// What a merge of the pull request of `task` would be now.
pub(crate) fn merge_target(task: &Task) -> Result<MergeTarget, Error> {
    let pull_request = task.pull_request_to_merge()?;
    let id = task.id;
    // One that can be merged has a status.
    let status = task.pull_request_status.as_ref();
    let base = status.map(|status| status.base.to_string());
    let into_queue = status.is_some_and(PullRequestStatus::has_merge_queue);
    let (Some(repository), Some(base)) = (repository_with(pull_request), base) else {
        return Err(no_open_pull_request(id));
    };
    Ok(MergeTarget {
        repository,
        number: pull_request.number,
        base,
        commit: pull_request.commit.clone(),
        into_queue,
    })
}

impl GitHub<'_> {
    /// How the repository allows a pull request to be merged, with the default first.
    pub(crate) fn merge_methods(&self) -> Result<Vec<MergeMethod>, Error> {
        let fields =
            "mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed viewerDefaultMergeMethod";
        let allowed: Option<Allowed> = self.query(fields, "")?;
        allowed
            .map(Allowed::methods)
            .filter(|methods| !methods.is_empty())
            .ok_or_else(|| Error::GitHub {
                detail: format!("it names no way to merge into {}", self.repository),
            })
    }

    /// Merges the pull request of `target`, unless its branch has moved.
    pub(crate) fn merge(&self, target: &MergeTarget, method: MergeMethod) -> Result<(), Error> {
        let path = format!("pulls/{}/merge", target.number);
        let request = json!({ "sha": target.commit, "merge_method": method });
        let answer: Merged = self
            .send("PUT", &path, &request)
            .map_err(|source| not_done("merged", target.number, source))?;
        answer.merged.then_some(()).ok_or_else(|| {
            let detail = "GitHub answered that it did not merge it".to_owned();
            not_done("merged", target.number, Error::GitHub { detail })
        })
    }

    /// Puts the pull request of `target` into the merge queue of its base branch, unless its
    /// branch has moved.
    pub(crate) fn enqueue(&self, target: &MergeTarget) -> Result<(), Error> {
        let number = target.number;
        let input = json!({
            "pullRequestId": self.place(number)?.id,
            "expectedHeadOid": target.commit,
        });
        let mutation = "mutation($input: EnqueuePullRequestInput!) { \
                        enqueuePullRequest(input: $input) { clientMutationId } }";
        self.mutate(mutation, &input)
            .map_err(|source| not_done("put into the merge queue", number, source))
    }

    /// Whether the pull request `number` is in the merge queue now.
    pub(crate) fn is_queued(&self, number: u64) -> Result<bool, Error> {
        Ok(self.place(number)?.is_in_merge_queue)
    }

    fn place(&self, number: u64) -> Result<Place, Error> {
        let fields = format!("pullRequest(number: {number}) {{ id isInMergeQueue }}");
        let found: Option<Placed> = self.query(&fields, "")?;
        let found = found.ok_or_else(|| Error::NoAccessToRepository {
            repository: self.repository.to_owned(),
        })?;
        Ok(found.pull_request)
    }

    /// Writes `reason` into the conversation of the pull request `number`, which is to be
    /// closed.
    pub(crate) fn comment(&self, number: u64, reason: &str) -> Result<(), Error> {
        let request = json!({ "body": reason });
        self.send("POST", &format!("issues/{number}/comments"), &request)
            .map(|IgnoredAny| ())
            .map_err(|source| {
                let what = "closed: the reason could not be written there";
                not_done(what, number, source)
            })
    }

    /// Closes the pull request `number` without a merge.
    pub(crate) fn close(&self, number: u64) -> Result<(), Error> {
        let request = json!({ "state": "closed" });
        let answer: Closed = self
            .send("PATCH", &format!("pulls/{number}"), &request)
            .map_err(|source| not_done("closed", number, source))?;
        (answer.state == "closed").then_some(()).ok_or_else(|| {
            let detail = format!("GitHub answered that it is {}", answer.state);
            not_done("closed", number, Error::GitHub { detail })
        })
    }
}

/// GitHub says why it refuses, which is all that the user needs. Another error says itself
/// what is missing.
fn not_done(what: &str, number: u64, error: Error) -> Error {
    match error {
        Error::GitHub { detail } | Error::NoAnswer { detail, .. } => {
            Error::other(format!("pull request #{number} was not {what}: {detail}"))
        }
        other => other,
    }
}

/// What GitHub answers to a merge. The rest of it is not used.
#[derive(Debug, Deserialize)]
struct Merged {
    merged: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Placed {
    pull_request: Place,
}

/// A pull request by what a mutation names it, and whether it is in the merge queue.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    id: String,
    is_in_merge_queue: bool,
}

/// What GitHub answers when a pull request is closed: the pull request.
#[derive(Debug, Deserialize)]
struct Closed {
    state: String,
}

#[derive(Debug, Deserialize)]
struct Allowed {
    #[serde(rename = "mergeCommitAllowed")]
    merge: bool,
    #[serde(rename = "squashMergeAllowed")]
    squash: bool,
    #[serde(rename = "rebaseMergeAllowed")]
    rebase: bool,
    #[serde(rename = "viewerDefaultMergeMethod")]
    default: String,
}

impl Allowed {
    fn methods(self) -> Vec<MergeMethod> {
        let mut methods = MergeMethod::VARIANTS.to_vec();
        methods.retain(|method| match method {
            MergeMethod::Merge => self.merge,
            MergeMethod::Squash => self.squash,
            MergeMethod::Rebase => self.rebase,
        });
        let default = self.default.to_lowercase();
        // The sort is stable, so the others keep their order.
        methods.sort_by_key(|method| method.as_str() != default);
        methods
    }
}

#[cfg(test)]
mod tests;
