//! Merging the pull request of a task, or closing it without a merge.
//!
//! Nook does neither on its own. The user confirms a [`MergeTarget`], and GitHub gets the
//! commit in it, so that it refuses to merge a branch that has moved meanwhile.

use strum::VariantArray as _;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Checks, Open, PullRequestState, Readiness, Review, repository_with};
use crate::Error;
use crate::event::PullRequest;
use crate::github::GitHub;
use crate::task::{Task, TaskId, TaskState};

/// What is merged, and where. The user confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeTarget {
    /// The repository on GitHub, as `owner/name`.
    pub repository: String,
    /// The number of the pull request.
    pub number: u64,
    /// The branch that it is merged into.
    pub base: String,
    /// The last commit of the pull request, which is the one that the gates ran on.
    pub commit: String,
}

/// How GitHub merges a pull request. The variants are in the order in which GitHub
/// lists them.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    strum::Display,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum MergeMethod {
    /// With a merge commit.
    Merge,
    /// As one new commit.
    Squash,
    /// With every commit made again on top of the base branch.
    Rebase,
}

impl MergeMethod {
    /// Its name on GitHub.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// What merging the pull request of a task would do. The answer to
/// [`Request::PlanMerge`](crate::protocol::Request::PlanMerge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergePlan {
    /// What the user has to confirm.
    pub target: MergeTarget,
    /// The title of the pull request.
    pub title: String,
    /// How many checks passed on the commit. None runs and none failed.
    pub checks: usize,
    /// The last approval or request for changes of each person who can write to the
    /// repository.
    pub reviews: Vec<Review>,
    /// How the repository allows it to be merged. The first one is the default that GitHub
    /// names, or else a merge commit. It is never empty.
    pub methods: Vec<MergeMethod>,
}

impl MergePlan {
    /// How the checks went, in a few words.
    #[must_use]
    pub fn checks_said(&self) -> String {
        match self.checks {
            0 => "none".to_owned(),
            1 => "✓ 1 check passed".to_owned(),
            count => format!("✓ {count} checks passed"),
        }
    }
}

impl Task {
    /// The pull request of the task if it can be merged now.
    ///
    /// # Errors
    ///
    /// Fails if there is none, if it has commits that Nook did not push, if it lacks
    /// [commits of the branch](crate::by_hand) that were not taken over, and if it cannot be merged
    /// now, and says why.
    pub fn pull_request_to_merge(&self) -> Result<&PullRequest, Error> {
        self.to_merge(&self.pull_request_readiness())
    }

    fn to_merge(&self, readiness: &Readiness<'_>) -> Result<&PullRequest, Error> {
        let pull_request = self
            .pull_request
            .as_ref()
            .filter(|_| !self.state.is_closed())
            .ok_or_else(|| no_open_pull_request(self.id))?;
        let why = match readiness {
            Readiness::Open(open) if open.can_be_merged() => {
                let left_out = { self.by_hand.as_ref() }
                    .and_then(|found| found.why_not_merged(pull_request.number));
                return left_out.map_or(Ok(pull_request), |why| Err(Error::other(why)));
            }
            Readiness::Open(open) if open.has_other_commits => {
                return Err(Error::other(format!(
                    "pull request #{} has commits that no gate checked, so merge it at {}",
                    pull_request.number, pull_request.url
                )));
            }
            Readiness::Open(open) => Some(stopped_by(open)),
            Readiness::NeedsYou(problems) => problems.first().map(ToString::to_string),
            Readiness::NotPushed if self.state != TaskState::Passed => {
                Some(format!("the task is {}", self.state))
            }
            Readiness::NotPushed => Some("it lacks the last commit of the task".to_owned()),
            Readiness::Merged => None,
        };
        Err(Error::other(format!(
            "pull request #{} cannot be merged now: {}",
            pull_request.number,
            why.unwrap_or_default()
        )))
    }

    /// The pull request of the task if it can be closed without a merge: if it is open, as
    /// far as Nook knows.
    ///
    /// # Errors
    ///
    /// Fails if there is none.
    pub fn pull_request_to_close(&self) -> Result<&PullRequest, Error> {
        let status = self.pull_request_status.as_ref();
        let is_open = status.is_none_or(|status| status.state == PullRequestState::Open);
        self.pull_request
            .as_ref()
            .filter(|_| is_open && !self.state.is_closed())
            .ok_or_else(|| no_open_pull_request(self.id))
    }
}

pub(crate) fn no_open_pull_request(id: TaskId) -> Error {
    Error::other(format!("task {id} has no open pull request"))
}

/// Why an open pull request that needs nothing of the user is not merged now.
fn stopped_by(open: &Open) -> String {
    match open.checks {
        Checks::Run => "its checks still run".to_owned(),
        Checks::Undecided => "GitHub has not decided about its last commit yet".to_owned(),
        Checks::Passed | Checks::None => open.stops.join(", "),
    }
}

/// What a merge of the pull request of `task` would be now.
pub(crate) fn merge_target(task: &Task) -> Result<MergeTarget, Error> {
    let pull_request = task.pull_request_to_merge()?;
    let id = task.id;
    // One that can be merged has a status.
    let status = task.pull_request_status.as_ref();
    let base = status.map(|status| status.base.to_string());
    let (Some(repository), Some(base)) = (repository_with(pull_request), base) else {
        return Err(no_open_pull_request(id));
    };
    Ok(MergeTarget {
        repository,
        number: pull_request.number,
        base,
        commit: pull_request.commit.clone(),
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
        Error::GitHub { detail } => {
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
