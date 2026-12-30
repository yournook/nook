//! What a person confirms before the pull request of a task is merged, or closed without a
//! merge.

use serde::{Deserialize, Serialize};

use super::readiness::if_open;
use super::{Checks, Open, Problem, PullRequestState, Readiness, Review};
use crate::Error;
use crate::event::PullRequest;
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
    /// Whether it goes into the merge queue of the base branch, and GitHub merges it from there if
    /// it passes.
    pub into_queue: bool,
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
    /// names, or else a merge commit. It is empty only if the pull request goes into a merge queue,
    /// whose settings say how.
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
        let mut readiness = self.pull_request_readiness();
        // To queue the same commit again is up to the user: the reason can have passed.
        if let Readiness::NeedsYou(problems) = &readiness
            && let [Problem::TakenOutOfQueue(_)] = problems[..]
            && let Some((open, status)) = self
                .pull_request
                .as_ref()
                .zip(self.pull_request_status.as_ref())
        {
            readiness = Readiness::Open(if_open(open, status));
        }
        self.to_merge(&readiness)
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

#[must_use]
pub fn no_open_pull_request(id: TaskId) -> Error {
    Error::other(format!("task {id} has no open pull request"))
}

/// Why an open pull request that needs nothing of the user is not merged now.
fn stopped_by(open: &Open) -> String {
    match open.checks {
        Checks::Run => "its checks still run".to_owned(),
        Checks::Undecided => "GitHub has not decided about its last commit yet".to_owned(),
        Checks::Queued => "it is in the merge queue already".to_owned(),
        Checks::Passed | Checks::None => open.stops.join(", "),
    }
}

#[cfg(test)]
mod tests;
