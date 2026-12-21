//! What is recorded about the pull request of a task. What GitHub says about it is in
//! `status.rs`.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;
use crate::subscription::TaskOverview;

/// A pull request on GitHub that has the changes of a task.
///
/// The data of [`Event::PullRequestRecorded`]. The commit of the task was pushed and is in an
/// open pull request. Recorded after each push, once GitHub has told which pull request it
/// is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
    /// Its title when it was recorded.
    pub title: String,
    /// The last commit of the task that Nook pushed to it.
    pub commit: String,
}

impl PullRequest {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview {
            overview.pull_request = Some(self);
            overview.pull_request_status = None;
            overview.pull_request_unreachable = None;
            overview.push_failed = None;
        }
    }
}

/// The data of [`Event::PushFailed`]. Nook could not push a Passed task on its own, or could
/// not open its pull request. It leaves that to the user from then on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushFailed {
    /// The commit of the task that its pull request lacks.
    pub commit: String,
    /// Why, and whether only the pull request is missing.
    pub detail: String,
}

impl PushFailed {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview {
            overview.push_failed = Some(self);
        }
    }
}
