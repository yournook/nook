//! What is recorded about the pull request of a task. What GitHub says about it is in
//! `status.rs`.

use serde::{Deserialize, Serialize};

/// A pull request on GitHub that has the changes of a task.
///
/// The data of [`Event::PullRequestRecorded`](crate::event::Event::PullRequestRecorded). The commit
/// of the task was pushed and is in an open pull request. Recorded after each push, once GitHub has
/// told which pull request it is.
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

/// The data of [`Event::PushFailed`](crate::event::Event::PushFailed). Nook could not push a Passed
/// task on its own, or could not open its pull request. It leaves that to the user from then on,
/// unless it `tries_again`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushFailed {
    /// The commit of the task that its pull request lacks.
    pub commit: String,
    /// Why, and whether only the pull request is missing.
    pub detail: String,
    /// Whether it was the update before the push that failed, see [`crate::earlier`]. The
    /// task then needs the user.
    pub in_update: bool,
    /// Whether there was only no connection. Nook does it again once GitHub answers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tries_again: bool,
}

impl PushFailed {
    /// Why it failed, for a person, and that they have nothing to do if Nook tries again.
    #[must_use]
    pub fn told(&self) -> String {
        let detail = &self.detail;
        if self.tries_again {
            format!("nook tries again: {detail}")
        } else {
            detail.clone()
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{PullRequest, PushFailed};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::pull_request::{
        Comment, Conflict, MergeQueue, Mergeability, PullRequestCheck, PullRequestCheckOutcome,
        PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
    };
    use std::time::{Duration, UNIX_EPOCH};

    #[must_use]
    pub fn sample_pull_request() -> PullRequest {
        PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix it".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    #[must_use]
    pub fn sample_status() -> PullRequestStatus {
        let check = |name: &str, outcome, job: Option<u64>| PullRequestCheck {
            name: name.to_owned(),
            outcome,
            url: Some("https://github.com/yournook/app/actions/runs/1/job/2".to_owned()),
            job,
            log: job.map(|job| format!("/n/projects/app/logs/7/pull-request/{job}.log").into()),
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
            rules: Rules::NeedsApproval,
            checks_registered: true,
            merge_queue: MergeQueue::TakenOut {
                id: "RFMQE_1".to_owned(),
                commit: "01d".to_owned(),
                reason: Some("failed checks".to_owned()),
            },
        }
    }

    #[must_use]
    pub fn sample_unreachable() -> PullRequestUnreachable {
        PullRequestUnreachable {
            last_answer: UNIX_EPOCH + Duration::from_millis(1_700_000_000_456),
            detail: "no answer after 60 seconds".to_owned(),
        }
    }

    #[must_use]
    pub fn sample_push_failed() -> PushFailed {
        PushFailed {
            commit: "c0ffee".to_owned(),
            detail: "the repository has no remote".to_owned(),
            in_update: false,
            tries_again: false,
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![
            sample_recorded(23, Event::PullRequestRecorded(sample_pull_request())),
            sample_recorded(24, Event::PullRequestObserved(Box::new(sample_status()))),
            sample_recorded(25, Event::PullRequestUnreachable(sample_unreachable())),
            sample_recorded(26, Event::PushFailed(sample_push_failed())),
        ]
    }
}
