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
        let status = status.map(|status| Event::PullRequestObserved(Box::new(status)));
        let events: Vec<Event> = [Event::PullRequestRecorded(pull_request)]
            .into_iter()
            .chain(status)
            .collect();
        self.record_if(id, events, |_| true)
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
            outcome,
            url: Some("https://github.com/yournook/app/actions/runs/1/job/2".to_owned()),
            job,
            log: job.map(|job| format!("/n/projects/app/logs/7/pull-request/{job}.log").into()),
            job_end: None,
        };
        PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0ffee".to_owned(),
            base: "main".to_owned(),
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
mod tests {
    use super::samples::{sample_pull_request, sample_status, sample_unreachable};
    use super::{PullRequest, PushFailed};
    use crate::event::CommitRecorded;
    use crate::protocol::Response;
    use crate::store::fixture::{Fixture, change, created};
    use crate::subscription::LiveTasks;
    use crate::task::{Task, TaskState};

    /// The task moves on while Nook tries to push it, so the failure can come too late.
    #[test]
    fn a_failed_push_is_kept_and_told_only_for_the_commit_of_a_passed_task() {
        use TaskState::{NeedsReview, Passed};
        let failed = PushFailed {
            commit: "c1".to_owned(),
            detail: "no remote".to_owned(),
            in_update: false,
        };
        let cases = [
            (Passed, "c1", Some(&failed)),
            (Passed, "c2", None),
            (NeedsReview, "c1", None),
            (NeedsReview, "c2", None),
        ];
        for (state, commit, expected) in cases {
            let fixture = Fixture::new();
            let mut store = fixture.open();
            let id = store.create_task(|_| created("nook/1")).unwrap().id;
            let commit = CommitRecorded {
                commit: commit.to_owned(),
                created: true,
            };
            store.record_commit(id, commit).unwrap();
            for step in [
                change(TaskState::Preparing, TaskState::Running, "ready"),
                change(TaskState::Running, TaskState::Verifying, "exited"),
                change(TaskState::Verifying, state, "checked"),
            ] {
                store.change_state(id, step).unwrap();
            }

            store.record_push_failed(id, failed.clone()).unwrap();

            let task = store.task(id).unwrap();
            assert_eq!(task.push_failed.as_ref(), expected, "{state:?}");
            // An open screen has it from the event alone.
            let mut live = LiveTasks::default();
            for event in store.events(id).unwrap() {
                live.apply(Response::Event(Box::new(event)));
            }
            assert_eq!(live.task(id), Some(&task), "{state:?}");
        }
    }

    #[test]
    fn a_status_is_made_anew_if_something_else_became_known_about_the_pull_request() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .record_pull_request(id, sample_pull_request())
            .unwrap();
        let now = store.task(id).unwrap();
        for seen in [
            Task {
                pull_request: None,
                ..now.clone()
            },
            Task {
                pull_request_status: Some(sample_status()),
                ..now.clone()
            },
            Task {
                pull_request_unreachable: Some(sample_unreachable()),
                ..now.clone()
            },
            Task {
                state: TaskState::Dropped,
                ..now.clone()
            },
        ] {
            let ask = || panic!("it does not matter whether it is wanted");
            let recorded = store.record_pull_request_status(&seen, sample_status(), ask);
            assert!(!recorded.unwrap());
        }

        // Whatever else the task does has nothing to do with it.
        let seen = Task {
            state: TaskState::Running,
            ..now.clone()
        };
        let mut record = |is_wanted| {
            let recorded = store.record_pull_request_status(&seen, sample_status(), || is_wanted);
            assert!(recorded.unwrap());
            store.task(id).unwrap().pull_request_status
        };
        assert_eq!(record(false), None);
        assert_eq!(record(true), Some(sample_status()));
    }

    #[test]
    fn the_last_pull_request_of_a_task_is_kept() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        assert_eq!(store.task(id).unwrap().pull_request, None);
        let pull_request = |commit: &str| PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix \"it\"".to_owned(),
            commit: commit.to_owned(),
        };

        for commit in ["c1", "c2"] {
            store.record_pull_request(id, pull_request(commit)).unwrap();
        }

        let task = store.task(id).unwrap();
        assert_eq!(task.pull_request, Some(pull_request("c2")));
        assert_eq!(fixture.open().task(id).unwrap(), task);
    }
}
