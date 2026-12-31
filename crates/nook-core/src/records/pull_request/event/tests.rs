use nook_protocol::event::CommitRecorded;

use super::samples::{sample_pull_request, sample_status, sample_unreachable};
use super::{PullRequest, PushFailed};
use crate::records::store::fixture::{Fixture, change, created};
use crate::records::task::{Task, TaskState};
use crate::service::protocol::Response;
use crate::service::subscription::LiveTasks;

/// The task moves on while Nook tries to push it, so the failure can come too late.
#[test]
fn a_failed_push_is_kept_and_told_only_for_the_commit_of_a_passed_task() {
    use TaskState::{NeedsReview, Passed};
    let failed = PushFailed {
        commit: "c1".to_owned(),
        detail: "no remote".to_owned(),
        in_update: false,
        tries_again: false,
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
