use crate::config::event::samples::sample_config;
use crate::event::samples::{change, created, recorded};
use crate::event::{
    CommitRecorded, ConfigRecorded, DiffSummary, Event, FileChange, HoldBy, MergeHeld, Origin,
    TaskCreated,
};
use crate::pull_request::event::samples::{sample_merge_started, sample_pull_request};
use crate::pull_request::{
    BaseChecks, BaseNow, IfNookMerges, MergeQueue, Mergeability, PullRequestCheck,
    PullRequestCheckOutcome, PullRequestState, PullRequestStatus, Rules, SettingsThere,
};
use crate::task::{Task, TaskState};

/// Nothing in it keeps Nook from the merge of [`sample_run_to_merge`].
#[must_use]
pub fn sample_status_to_merge() -> PullRequestStatus {
    let settings = SettingsThere {
        commit: sample_config().config_commit,
        are_there: true,
    };
    PullRequestStatus {
        state: PullRequestState::Open,
        commit: sample_pull_request().commit,
        base: "main".into(),
        base_commit: Some("ba5e2".to_owned()),
        mergeability: Mergeability::Clean,
        checks: vec![PullRequestCheck {
            name: "test".to_owned(),
            outcome: PullRequestCheckOutcome::Passed,
            url: None,
            job: Some(1),
            proves_nothing: false,
            log: None,
        }],
        reviews: Vec::new(),
        comments: Vec::new(),
        has_more: false,
        is_draft: false,
        rules: Rules::Met,
        checks_registered: true,
        had_time_for_checks: true,
        has_checks_to_come: false,
        has_open_suite: false,
        is_before_base_moved: false,
        base_now: Some(BaseNow {
            checks: BaseChecks::Workflows,
            merge_base: Some("ba5e".to_owned()),
        }),
        if_nook_merges: Some(Box::new(IfNookMerges {
            settings: Some(settings),
            ..IfNookMerges::default()
        })),
        merge_queue: MergeQueue::NoQueue,
    }
}

/// What happens to a task until Nook merges it, if the settings ask for that.
#[must_use]
pub fn sample_run_to_merge(task: TaskCreated, auto_merge: bool) -> Vec<Event> {
    let moved = |from, to| Event::StateChanged(change(from, to, "why"));
    vec![
        Event::TaskCreated(task),
        Event::ConfigRecorded(ConfigRecorded {
            auto_merge,
            ..sample_config()
        }),
        moved(TaskState::Preparing, TaskState::Running),
        moved(TaskState::Running, TaskState::Verifying),
        Event::CommitRecorded(CommitRecorded {
            commit: sample_pull_request().commit,
            created: true,
        }),
        Event::DiffSummaryRecorded(DiffSummary {
            base_commit: "ba5e".to_owned(),
            skips_ci: Some(false),
            files: vec![FileChange {
                path: "src/lib.rs".to_owned(),
                is_new: false,
                added: Some(1),
                deleted: Some(0),
            }],
        }),
        moved(TaskState::Verifying, TaskState::Passed),
        Event::PullRequestRecorded(sample_pull_request()),
        Event::PullRequestObserved(Box::new(sample_status_to_merge())),
    ]
}

/// After [`sample_run_to_merge`] and `then`.
#[must_use]
pub fn sample_task_to_merge(then: impl IntoIterator<Item = Event>) -> Task {
    let mut events = sample_run_to_merge(created("nook/1"), true);
    events.extend(then);
    let events = recorded(events);
    { events.iter() }
        .fold(None, Task::after)
        .expect("the first event creates it")
}

#[must_use]
pub fn sample_hold(by: HoldBy, what: Option<Origin>) -> Event {
    Event::MergeHeld(MergeHeld {
        held: true,
        by,
        what,
        ends: None,
    })
}

/// What an interrupted gate can have left.
#[must_use]
pub fn sample_hold_of_gate() -> Event {
    let what = Origin::InGates {
        names: vec!["src/plan.rs".to_owned(), "src/invoice.rs".to_owned()],
        more: 1,
        is_interrupted: true,
    };
    sample_hold(HoldBy::Nobody, Some(what))
}

#[must_use]
pub fn sample_in_merge_queue() -> Event {
    let status = sample_status_to_merge();
    let merge_queue = MergeQueue::Queued {
        id: "1".to_owned(),
        commit: status.commit.clone(),
    };
    Event::PullRequestObserved(Box::new(PullRequestStatus {
        merge_queue,
        ..status
    }))
}

/// Nook merged it, and the task is closed for that.
#[must_use]
pub fn sample_merged_by_nook() -> [Event; 3] {
    [
        Event::MergeStarted(sample_merge_started()),
        Event::PullRequestObserved(Box::new(PullRequestStatus {
            state: PullRequestState::Merged,
            ..sample_status_to_merge()
        })),
        Event::StateChanged(change(TaskState::Passed, TaskState::Merged, "merged")),
    ]
}
