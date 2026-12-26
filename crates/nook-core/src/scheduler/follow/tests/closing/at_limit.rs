//! Tests of a closed pull request whose task waits for the end of a usage limit. A rule comes before
//! the resume, and the resume decides nothing about the pull request.

use super::*;
use crate::next_start::{NextStart, StartReason};
use crate::store::fixture::change;
use crate::task::event::samples::sample_limit;

impl Fixture {
    /// The agent of task `number`, which has passed, ran again and stopped at a limit that is over
    /// by now.
    async fn stops_at_limit(&self, number: u64) {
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

    fn planned(&self, number: u64) -> NextStart {
        let task = self.store().task(id(number)).unwrap();
        task.next_start().unwrap()
    }

    /// Starts task `number` as `planned`, as the daemon does once that is due.
    async fn start_as(&self, number: u64, planned: NextStart) {
        let scheduler = self.scheduler.clone();
        let now = SystemTime::now();
        let start = move || scheduler.start_planned(&project(), id(number), planned, now);
        spawn_blocking(start).await.unwrap();
    }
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
