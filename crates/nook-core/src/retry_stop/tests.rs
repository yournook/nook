use std::time::{Duration, UNIX_EPOCH};

use strum::VariantArray;

use super::{FAILURES_IN_A_ROW, RetryStop, RunEnd, Streak};
use crate::config::event::samples::sample_config;
use crate::config::{Failure, RetryRule};
use crate::event::{
    ConfigRecorded, Event, HeardOfRefs, RecordedEvent, RefChange, RefsChanged, RetriesAllowed,
    StateChanged,
};
use crate::store::fixture::created;
use crate::task::event::samples::sample_limit;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// The tasks 1 and 2 of a project, each of which has failed once and may be retried often.
struct Project {
    tasks: [Option<Task>; 2],
    streak: Streak,
    seq: u64,
}

impl Project {
    fn new() -> Self {
        let mut project = Self {
            tasks: [None, None],
            streak: Streak::default(),
            seq: 0,
        };
        for id in [1, 2] {
            project.record(id, Event::TaskCreated(created(&format!("nook/{id}"))));
            project.record(
                id,
                Event::ConfigRecorded(ConfigRecorded {
                    retry: RetryRule {
                        max: 50,
                        wait: Duration::ZERO,
                        on: vec![Failure::Check, Failure::Agent, Failure::Timeout],
                    },
                    ..sample_config()
                }),
            );
            project.fire(id, Trigger::PreparationSucceeded);
            project.fire(id, Trigger::AgentFailed);
        }
        project
    }

    fn record(&mut self, id: u64, event: Event) {
        self.seq += 1;
        let recorded = RecordedEvent {
            seq: self.seq,
            task: TaskId::new(id).unwrap(),
            recorded_at: UNIX_EPOCH + Duration::from_secs(self.seq),
            event,
        };
        let task = &mut self.tasks[usize::try_from(id).unwrap() - 1];
        self.streak.take(task.as_ref(), &recorded);
        *task = Task::after(task.take(), &recorded);
    }

    fn task(&self, id: u64) -> &Task {
        self.tasks[usize::try_from(id).unwrap() - 1]
            .as_ref()
            .unwrap()
    }

    fn change(&self, id: u64, trigger: Trigger) -> StateChanged {
        let change = StateChanged::new(self.task(id).state, trigger, "test".to_owned()).unwrap();
        let failure = (trigger == Trigger::AgentFailed).then_some(Failure::Agent);
        let failure = failure.or(change.failure);
        change.with_failure(failure)
    }

    fn fire(&mut self, id: u64, trigger: Trigger) {
        let change = self.change(id, trigger);
        self.record(id, Event::StateChanged(change));
    }

    /// Nook retries the task `id` by itself, and the agent is at work.
    fn retry(&mut self, id: u64) {
        self.fire(id, Trigger::AutoRetry);
        if self.task(id).state == TaskState::Preparing {
            self.fire(id, Trigger::PreparationSucceeded);
        }
    }

    fn retry_fails(&mut self, id: u64) {
        self.retry(id);
        self.fire(id, Trigger::AgentFailed);
    }

    fn retry_passes(&mut self, id: u64) {
        self.retry(id);
        self.fire(id, Trigger::AgentSucceeded);
        self.fire(id, Trigger::ChecksPassed);
    }

    /// How many automatic retries still have to fail until they are stopped.
    fn left(&self) -> u32 {
        assert_eq!(self.streak.stop, None);
        FAILURES_IN_A_ROW - self.streak.failed
    }
}

#[test]
fn five_failures_in_a_row_of_any_tasks_stop_the_retries_and_the_first_runs_do_not_count() {
    let mut project = Project::new();
    assert_eq!(project.left(), 5);
    for id in [1, 2, 1, 1] {
        project.retry_fails(id);
    }
    assert_eq!(project.left(), 1);

    project.retry_fails(2);

    let stop = RetryStop {
        task: TaskId::new(2).unwrap(),
        at: UNIX_EPOCH + Duration::from_secs(project.seq),
    };
    assert_eq!(project.streak.stop(), Some(stop));
    let says = "nook stopped the automatic retries: 5 failed in a row, the last one in task 2";
    assert_eq!(stop.to_string(), says);
}

#[test]
fn a_pass_after_an_automatic_retry_begins_the_count_anew_and_another_pass_does_not() {
    let mut project = Project::new();
    project.retry_fails(1);
    project.retry_fails(1);
    // A person helps with the other task, which says nothing about a retry by itself.
    project.fire(2, Trigger::Retry);
    project.fire(2, Trigger::PreparationSucceeded);
    project.fire(2, Trigger::AgentSucceeded);
    project.fire(2, Trigger::ChecksPassed);
    assert_eq!(project.left(), 3);

    project.retry_passes(1);

    assert_eq!(project.left(), 5);
}

#[test]
fn a_run_of_a_person_does_not_count_and_neither_does_a_recheck_after_an_automatic_retry() {
    let mut project = Project::new();
    project.fire(1, Trigger::Retry);
    project.fire(1, Trigger::PreparationSucceeded);
    project.fire(1, Trigger::AgentFailed);
    assert_eq!(project.left(), 5);

    project.retry(1);
    project.fire(1, Trigger::AgentSucceeded);
    project.fire(1, Trigger::CheckFailed);
    assert_eq!(project.left(), 4);
    project.fire(1, Trigger::Recheck);
    project.fire(1, Trigger::CheckFailed);
    assert_eq!(project.left(), 4);
    project.fire(1, Trigger::Recheck);
    project.fire(1, Trigger::ChecksPassed);
    assert_eq!(project.left(), 4);
}

#[test]
fn a_stop_stays_as_it_is_whatever_ends_afterwards_until_a_person_allows_the_retries() {
    let mut project = Project::new();
    // It runs already when the retries are stopped.
    project.retry(2);
    for _ in 0..FAILURES_IN_A_ROW {
        project.retry_fails(1);
    }
    let stop = project.streak.stop();
    assert_eq!(stop.map(|stop| stop.task), TaskId::new(1));

    project.fire(2, Trigger::AgentFailed);
    assert_eq!(project.streak.stop(), stop);
    project.retry_passes(1);
    for _ in 0..FAILURES_IN_A_ROW {
        project.retry_fails(2);
    }
    assert_eq!(project.streak.stop(), stop);

    project.record(1, Event::RetriesAllowed(RetriesAllowed {}));
    assert_eq!(project.left(), 5);
}

#[test]
fn only_an_end_that_the_task_or_its_surroundings_caused_says_something() {
    use Trigger::{
        AgentFailed, AgentTimedOut, CheckFailed, CheckNotStarted, ChecksPassed, CommitFailed,
        PreparationFailed,
    };
    let fails = [
        PreparationFailed,
        AgentFailed,
        AgentTimedOut,
        CommitFailed,
        CheckFailed,
        CheckNotStarted,
    ];
    for &trigger in Trigger::VARIANTS {
        let expected = if fails.contains(&trigger) {
            Some(RunEnd::Failed)
        } else {
            (trigger == ChecksPassed).then_some(RunEnd::Passed)
        };
        assert_eq!(RunEnd::of(trigger), expected, "{trigger:?}");
    }
}

#[test]
fn an_automatic_retry_that_says_nothing_leaves_the_count_as_it_was() {
    let ends = [
        Trigger::Interrupted,
        Trigger::DaemonCrashed,
        Trigger::SettingsChanged,
    ];
    for end in ends {
        let mut project = Project::new();
        project.retry_fails(1);
        project.retry(1);
        project.fire(1, Trigger::AgentSucceeded);
        project.fire(1, end);
        assert_eq!(project.left(), 4, "{end:?}");
    }

    let mut project = Project::new();
    project.retry_fails(1);
    project.retry(1);
    project.fire(1, Trigger::AgentSucceeded);
    project.fire(1, Trigger::SignalsFound);
    project.fire(1, Trigger::Approve);
    assert_eq!(project.left(), 4, "a person decided");
}

#[test]
fn a_usage_limit_says_nothing() {
    let mut project = Project::new();
    project.retry(1);
    let failed = project.change(1, Trigger::AgentFailed);
    assert_eq!(failed.run_end, Some(RunEnd::Failed));
    let at_limit = failed.clone().with_usage_limit(Some(sample_limit()));
    assert_eq!(at_limit.run_end, None);
    assert_eq!(failed.clone().with_usage_limit(None), failed);

    project.record(1, Event::StateChanged(at_limit));

    assert_eq!(project.left(), 5);
}

#[test]
fn a_run_in_which_a_protected_setting_changed_does_not_count_whatever_else_failed() {
    let mut project = Project::new();
    project.retry(1);
    let changed = RefsChanged {
        changes: vec![RefChange {
            name: "config core.hooksPath".to_owned(),
            old: None,
            new: Some("new".to_owned()),
        }],
        pulled: Vec::new(),
        heard: HeardOfRefs::NoChange,
    };
    project.record(1, Event::RefsChanged(changed));
    project.fire(1, Trigger::AgentFailed);
    assert_eq!(project.left(), 5);
}

#[test]
fn an_end_from_an_older_nook_does_not_count() {
    let mut project = Project::new();
    for _ in 0..FAILURES_IN_A_ROW {
        project.retry(1);
        let mut end = serde_json::to_value(project.change(1, Trigger::AgentFailed)).unwrap();
        assert_eq!(
            end.as_object_mut().unwrap().remove("run_end").unwrap(),
            "failed"
        );
        let end = serde_json::from_value(end).unwrap();
        project.record(1, Event::StateChanged(end));
    }
    assert_eq!(project.left(), 5);
}

#[test]
fn a_task_awaits_an_automatic_retry_once_it_failed_and_also_in_the_queue() {
    let mut project = Project::new();
    assert!(project.task(1).awaits_auto_retry());
    project.fire(1, Trigger::AutoRetryAtLimit);
    assert_eq!(project.task(1).state, TaskState::Queued);
    assert!(project.task(1).awaits_auto_retry());
    project.fire(1, Trigger::SlotFreed);
    assert!(!project.task(1).awaits_auto_retry(), "it runs");

    project.fire(2, Trigger::RetryAtLimit);
    assert_eq!(project.task(2).state, TaskState::Queued);
    assert!(!project.task(2).awaits_auto_retry(), "a person asked");
}
