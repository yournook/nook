//! Tests of a closed pull request whose task waits for the end of a usage limit. A rule comes before
//! the resume, and the resume decides nothing about the pull request.
//! They protect `docs/terminal-ui/usage.md#a-task-that-waits-for-its-limit`.

use std::os::unix::fs::OpenOptionsExt as _;
use std::process::Command;

use rustix::fs::OFlags;

use super::*;
use crate::Error;
use crate::next_start::{NextStart, StartReason};
use crate::store::fixture::change;
use crate::task::event::samples::sample_limit;

impl Fixture {
    /// The agent of task `number`, which has passed, ran again and stopped at a limit that is over
    /// by now.
    pub(super) async fn stops_at_limit(&self, number: u64) {
        self.until_over(number).await;
        let stop = change(TaskState::Running, TaskState::Error, "usage limit");
        let stop = stop.with_usage_limit(Some(sample_limit()));
        let mut store = self.store();
        let runs = change(TaskState::Passed, TaskState::Running, "it runs again");
        store.change_state(id(number), runs).unwrap();
        store
            .change_state(id(number), stop.waiting_for_limit(true))
            .unwrap();
        assert_eq!(self.planned(number).why, StartReason::LimitOver);
    }

    pub(super) fn planned(&self, number: u64) -> NextStart {
        let task = self.store().task(id(number)).unwrap();
        task.next_start().unwrap()
    }

    /// Starts task `number` as `planned`, as the daemon does once that is due.
    pub(super) async fn start_as(&self, number: u64, planned: NextStart) {
        let scheduler = self.scheduler.clone();
        let now = SystemTime::now();
        let start = move || scheduler.start_planned(&project(), id(number), planned, now);
        spawn_blocking(start).await.unwrap();
    }

    /// Records that task 1 could not start as `planned`.
    fn fails_to_start(&self, planned: NextStart) {
        let detail = "a mistake in nook.toml".to_owned();
        let mut store = self.store();
        store.record_start_failed(id(1), planned, detail).unwrap();
        assert!(self.task().start_failed.is_some());
    }

    /// Checks that task 1 does not start as `planned`, and that nothing is recorded about it.
    async fn assert_does_not_start(&self, planned: NextStart) {
        let events = self.events();
        self.start_as(1, planned).await;
        assert_eq!(self.events(), events);
        assert_eq!(self.task().state, TaskState::Error);
    }

    /// Checks that task 1 starts as `planned`, and waits for its end.
    async fn assert_starts(&self, planned: NextStart) {
        let runs = self.task().runs;
        self.start_as(1, planned).await;
        let resumed = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(resumed.runs, runs + 1, "{}", resumed.reason);
        self.until_over(1).await;
    }
}

/// A person has to decide then, so the task is under Needs you.
#[tokio::test]
async fn a_task_at_its_limit_is_not_resumed_after_its_drop_was_refused() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit(1).await;
    git(&fixture.task().worktree, &["worktree", "lock", "."]);
    fixture.close_on_github().await;
    let planned = fixture.planned(1);
    fixture.fails_to_start(planned);

    fixture.assert_refused("it is locked").await;

    let task = fixture.task();
    assert_eq!((task.next_start(), task.start_failed.clone()), (None, None));
    assert!(!task.can_decline_resume());
    fixture.assert_does_not_start(planned).await;
    fixture.start_another_daemon();
    fixture.round().await;
    fixture.assert_does_not_start(planned).await;
}

/// The refusal is only in memory then.
#[tokio::test]
async fn a_task_at_its_limit_is_not_resumed_while_a_refusal_cannot_be_recorded() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit(1).await;
    fixture.close_on_github().await;
    fixture.round().await;
    let left = NotDropped {
        rule: sample_label(),
        why: "it is locked".to_owned(),
        refused: true,
        about_close: false,
    };
    fixture.scheduler.change_put_offs(&project(), |known| {
        let error = Error::other("the disk is full");
        known.about(&project(), id(1)).refuse(left, &error);
    });
    fixture.assert_does_not_start(fixture.planned(1)).await;
}

#[tokio::test]
async fn a_task_at_its_limit_is_resumed_if_only_the_rights_of_a_person_were_missing() {
    let mut fixture = Fixture::from_issue().await;
    let by_its_author = LabeledIssue {
        closed_by: Some(("User", "mika")),
        ..OF_A_STRANGER
    };
    fixture.github.set_labeled_issues(&[by_its_author]);
    fixture.stops_at_limit(1).await;
    fixture.close_on_github().await;
    let planned = fixture.planned(1);
    fixture.fails_to_start(planned);
    fixture.round().await;
    assert_eq!(fixture.rules().await.len(), 1);
    assert!(fixture.task().start_failed.is_some());
    fixture.assert_starts(planned).await;
}

#[tokio::test]
async fn a_task_at_its_limit_waits_until_this_daemon_has_heard_about_its_closed_pull_request() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit(1).await;
    // The round that hears of the close has not asked for the label yet.
    fixture.close_on_github().await;
    let planned = fixture.planned(1);
    fixture.assert_does_not_start(planned).await;
    fixture.round().await;
    fixture.label();

    fixture.start_another_daemon();
    fixture.assert_does_not_start(planned).await;
    // No answer says nothing about the label.
    fixture.github.fail(Some("no network"));
    fixture.round().await;
    fixture.assert_does_not_start(planned).await;
    fixture.github.fail(None);
    // The failure would let the next round out.
    fixture.memory = Some(Memory::default());
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}

#[tokio::test]
async fn a_drop_for_the_issue_comes_first_also_while_the_issue_cannot_be_read() {
    let mut fixture = Fixture::from_issue().await;
    fixture.github.set_labeled_issues(&[NOT_PLANNED]);
    fixture.stops_at_limit(1).await;
    fixture.close_on_github().await;
    let planned = fixture.planned(1);
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.round().await;
    let put_off = fixture.put_off().await;
    assert!(put_off.starts_with(BY_ISSUE), "{put_off}");

    fixture.github.break_issue_of_task(Some(7));
    fixture.round().await;
    assert_eq!(fixture.put_off().await, put_off);
    fixture.assert_does_not_start(planned).await;

    // Now it is certain that no rule asks for it.
    fixture.github.break_issue_of_task(None);
    fixture.github.set_labeled_issues(&[LabeledIssue::new(7)]);
    fixture.round().await;
    assert_eq!(fixture.put_off().await, "");
    drop(pushing);
    fixture.assert_starts(planned).await;
}

#[tokio::test]
async fn a_task_at_its_limit_is_not_resumed_while_its_drop_is_put_off_nor_after_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit(1).await;
    fixture.close_on_github().await;
    fixture.label();
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.round().await;
    let put_off = fixture.put_off().await;
    assert!(put_off.contains("the task is being pushed"), "{put_off}");

    let (events, planned) = (fixture.events(), fixture.planned(1));
    fixture.start_as(1, planned).await;

    assert_eq!(fixture.task().state, TaskState::Error);
    assert_eq!(fixture.events(), events);
    // A person can still see that it is planned, and prevent it.
    assert!(fixture.task().can_decline_resume());

    drop(pushing);
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
    let dropped = fixture.task();
    assert_eq!((dropped.next_start(), dropped.no_resume()), (None, None));
    let events = fixture.events();
    fixture.start_as(1, planned).await;
    assert_eq!(fixture.events(), events);
}

/// The settings are a pipe, so that the start waits between its first look and the start, as it does
/// for the lock of the project during a long teardown.
#[tokio::test]
async fn a_task_at_its_limit_is_not_resumed_if_a_rule_asks_for_its_drop_while_the_start_waits() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit(1).await;
    fixture.close_on_github().await;
    // No rule asks for it yet.
    fixture.round().await;
    let settings = NookDir::new(fixture.home.nook_dir()).config_file();
    fs::remove_file(&settings).unwrap();
    let made = crate::spawn::output(Command::new("mkfifo").arg(&settings)).unwrap();
    assert!(made.status.success());

    let scheduler = fixture.scheduler.clone();
    let asks = spawn_blocking(move || {
        let pipe = wait_until(LONG, || {
            // Without a reader, this fails instead of waiting for one.
            let nonblocking = OFlags::NONBLOCK.bits().cast_signed();
            let mut options = fs::OpenOptions::new();
            options
                .write(true)
                .custom_flags(nonblocking)
                .open(&settings)
        });
        scheduler.change_put_offs(&project(), |known| {
            known.about(&project(), id(1)).is_asked_by(&sample_label());
        });
        fs::remove_file(&settings).unwrap();
        drop(pipe);
    });
    fixture.assert_does_not_start(fixture.planned(1)).await;
    asks.await.unwrap();
    assert!(fixture.task().start_failed.is_none());
}

/// A round drops only one task of a project.
#[tokio::test]
async fn a_task_at_its_limit_is_not_resumed_while_another_one_is_dropped_first() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.run("echo other > code").await;
    fixture.push(id(2)).await;
    fixture.stops_at_limit(2).await;
    fixture.github.close(2);
    fixture.close_on_github().await;
    for number in [1, 2] {
        let labels = &[(WONTFIX, Some("mika"))];
        fixture.github.set_pull_request_labels(number, labels);
    }
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);

    fixture.start_as(2, fixture.planned(2)).await;

    let waits = fixture.store().task(id(2)).unwrap();
    assert_eq!(waits.state, TaskState::Error);
    fixture.round().await;
    fixture.assert_dropped(2, "PR #2 was closed, and it has the label");
}

#[tokio::test]
async fn a_resume_after_a_limit_leaves_the_closed_pull_request_to_a_person_or_a_rule() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.stops_at_limit(1).await;
    fixture.close_on_github().await;
    // The drop is put off, and then nobody asks for it anymore.
    fixture.label();
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.round().await;
    drop(pushing);
    fixture.github.set_pull_request_labels(1, &[]);
    fixture.round().await;
    let runs = fixture.task().runs;

    fixture.start_as(1, fixture.planned(1)).await;

    let resumed = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(resumed.runs, runs + 1, "{}", resumed.reason);
    fixture.until_over(1).await;
    assert!(fixture.task().waits_for_a_rule());
    fixture.label();
    fixture.round().await;
    fixture.assert_dropped(1, BY_LABEL);
}
