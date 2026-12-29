//! What is recorded about the pull request of a task. What GitHub says about it is in
//! `status.rs`.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::pull_request::PullRequestStatus;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};

/// A pull request on GitHub that has the changes of a task.
///
/// The data of [`Event::PullRequestRecorded`]. The commit of the task was pushed and is in an
/// open pull request. Recorded after each push, once GitHub has told which pull request it
/// is, and once a commit has passed that a person [pushed](crate::by_hand::pushed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    /// Its number in the repository.
    pub number: u64,
    /// Its page.
    pub url: String,
    /// Its title when it was recorded.
    pub title: String,
    /// The last commit of the task that Nook pushed to it, or that passed after a person did.
    pub commit: String,
}

/// The data of [`Event::PushFailed`]. Nook could not push a Passed task on its own, or could
/// not open its pull request. It leaves that to the user from then on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushFailed {
    /// The commit of the task that its pull request lacks.
    pub commit: String,
    /// Why, and whether only the pull request is missing.
    pub detail: String,
    /// Whether it was the update before the push that failed, see [`crate::earlier`]. The
    /// task then needs the user.
    pub in_update: bool,
}

impl EventStore {
    /// Records the pull request that has the changes of a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_pull_request(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
    ) -> Result<(), Error> {
        self.record(id, Event::PullRequestRecorded(pull_request))
    }

    /// Records the pull request that a commit of a task was pushed to, and what is left
    /// of its `status` after that.
    pub(crate) fn record_push(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
        status: Option<PullRequestStatus>,
    ) -> Result<(), Error> {
        self.record_push_if(id, pull_request, status, |_| true)
            .map(drop)
    }

    /// Like [`record_push`](Self::record_push), if the task `may` get it as it is then. Returns
    /// whether it did.
    pub(crate) fn record_push_if(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
        status: Option<PullRequestStatus>,
        may: impl FnOnce(&Task) -> bool,
    ) -> Result<bool, Error> {
        let status = status.map(|status| Event::PullRequestObserved(Box::new(status)));
        let events: Vec<Event> = [Event::PullRequestRecorded(pull_request)]
            .into_iter()
            .chain(status)
            .collect();
        let mut is_recorded = false;
        self.record_if(id, events, |now| {
            is_recorded = may(now);
            is_recorded
        })?;
        Ok(is_recorded)
    }

    /// Records what GitHub said about `pull_request`, or that it does not answer, unless
    /// the task has been pushed since it was asked.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_about_pull_request(
        &mut self,
        id: TaskId,
        pull_request: &PullRequest,
        event: Event,
    ) -> Result<(), Error> {
        self.record_if(id, vec![event], |task| {
            task.pull_request.as_ref() == Some(pull_request)
        })
    }

    /// Records the new `status` of the pull request of `task`, which was made from what `task`
    /// says about it, if `is_wanted` then.
    ///
    /// Returns `false` and records nothing if something else became known about the pull
    /// request meanwhile. The caller has to make the status anew from that, so that neither
    /// of the two is lost.
    pub(crate) fn record_pull_request_status(
        &mut self,
        task: &Task,
        status: PullRequestStatus,
        is_wanted: impl FnOnce() -> bool,
    ) -> Result<bool, Error> {
        let event = Event::PullRequestObserved(Box::new(status));
        let mut is_up_to_date = false;
        self.record_if(task.id, vec![event], |now| {
            is_up_to_date = now.pull_request == task.pull_request
                && now.pull_request_status == task.pull_request_status
                && now.pull_request_unreachable == task.pull_request_unreachable
                && now.state.is_closed() == task.state.is_closed();
            is_up_to_date && is_wanted()
        })?;
        Ok(is_up_to_date)
    }

    /// Records that Nook could not push a task on its own, unless the task is not Passed
    /// with that commit anymore.
    pub(crate) fn record_push_failed(
        &mut self,
        id: TaskId,
        failed: PushFailed,
    ) -> Result<(), Error> {
        let commit = failed.commit.clone();
        self.record_if(id, vec![Event::PushFailed(failed)], |task| {
            task.state == TaskState::Passed && task.commit == Some(commit)
        })
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{PullRequest, PushFailed};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::pull_request::{
        Comment, Conflict, Mergeability, PullRequestCheck, PullRequestCheckOutcome,
        PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
    };

    pub(crate) fn sample_pull_request() -> PullRequest {
        PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix it".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    pub(crate) fn sample_status() -> PullRequestStatus {
        let check = |name: &str, outcome, job: Option<u64>| PullRequestCheck {
            name: name.to_owned(),
            alike: None,
            source: None,
            outcome,
            kept: false,
            url: Some("https://github.com/yournook/app/actions/runs/1/job/2".to_owned()),
            job,
            log: job.map(|job| format!("/n/projects/app/logs/7/pull-request/{job}.log").into()),
            job_end: None,
        };
        PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0ffee".to_owned(),
            base: "main".into(),
            base_commit: Some("ba5e2".to_owned()),
            mergeability: Mergeability::Conflict(Conflict {
                base_commit: "ba5e2".to_owned(),
                files: Some(vec!["src/lib.rs".to_owned()]),
            }),
            checks: vec![
                check("build", PullRequestCheckOutcome::Passed, None),
                check("test", PullRequestCheckOutcome::Failed, Some(2)),
                check("lint", PullRequestCheckOutcome::Running, None),
                check("docs", PullRequestCheckOutcome::RunningAgain, None),
            ],
            reviews: vec![
                Review {
                    id: "PRR_1".to_owned(),
                    author: "mika".to_owned(),
                    verdict: ReviewVerdict::ChangesRequested,
                    is_answered: false,
                },
                Review {
                    id: "PRR_2".to_owned(),
                    author: "noor".to_owned(),
                    verdict: ReviewVerdict::Approved,
                    is_answered: true,
                },
            ],
            comments: vec![
                Comment {
                    author: "mika".to_owned(),
                    path: Some("src/lib.rs".to_owned()),
                    line: Some(12),
                    body: "Why 3?".to_owned(),
                    by_member: true,
                },
                Comment {
                    author: "noor".to_owned(),
                    path: None,
                    line: None,
                    body: "Nice.".to_owned(),
                    by_member: false,
                },
            ],
            has_more: false,
            is_draft: true,
            auto_merge: Some(true),
            rules: Rules::NeedsApproval,
            checks_registered: true,
        }
    }

    pub(crate) fn sample_unreachable() -> PullRequestUnreachable {
        PullRequestUnreachable {
            last_answer: UNIX_EPOCH + Duration::from_millis(1_700_000_000_456),
            detail: "no answer after 60 seconds".to_owned(),
        }
    }

    pub(crate) fn sample_push_failed() -> PushFailed {
        PushFailed {
            commit: "c0ffee".to_owned(),
            detail: "the repository has no remote".to_owned(),
            in_update: false,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![
            sample_recorded(23, Event::PullRequestRecorded(sample_pull_request())),
            sample_recorded(24, Event::PullRequestObserved(Box::new(sample_status()))),
            sample_recorded(25, Event::PullRequestUnreachable(sample_unreachable())),
            sample_recorded(26, Event::PushFailed(sample_push_failed())),
        ]
    }
}

#[cfg(test)]
mod tests;
