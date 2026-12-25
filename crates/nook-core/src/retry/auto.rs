//! The automatic retries of a task: how many it had, and whether another one comes.
//!
//! All of it is derived from the events of the task, like the task itself. So a daemon that
//! starts later finds the same, and nothing has to be recorded between a failure and the retry.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::config::OnFail;
use crate::event::{CheckOutcome, CheckResult, StateChanged};
use crate::next_start::{NextStart, StartReason};
use crate::retry::rule::{Failure, RetryRule};
use crate::task::TaskState;

/// What decides about the next automatic retry of a task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRetries {
    /// The rule that the task started with, once it has. A later one does not reach it.
    rule: Option<RetryRule>,
    /// How many it had. Nothing sets this back, also not a retry of the user.
    had: u32,
    /// Why the task stopped, if its agent could fix that. Any other change of the state, such
    /// as one by the user, takes it away, and the next retry with it.
    failure: Option<Failure>,
    /// The gates that failed the task since its checks began last.
    failing: Vec<String>,
    /// The first of them that had also failed before, and ran again since.
    failing_again: Option<String>,
    /// Those of the last checks that came to a verdict.
    failed_last: Vec<String>,
    /// One that failed the last checks and also those before.
    failed_twice: Option<String>,
    /// Whether a protected Git setting changed in this run. The user has to look at that,
    /// whatever else went wrong.
    changed_settings: bool,
}

/// The automatic retries of a task, for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRetryReport {
    /// How many the task had.
    pub had: u32,
    /// How many its settings still allow. None of them starts after `same_gate`.
    pub left: u32,
    /// The gate that failed twice in a row, if that is why no other retry starts.
    pub same_gate: Option<String>,
}

impl AutoRetries {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Takes in the settings of a run. Only those of the first one count.
    pub(crate) fn keep_rule(&mut self, rule: &RetryRule) {
        self.rule.get_or_insert_with(|| rule.clone());
    }

    pub(crate) fn note_result(&mut self, result: &CheckResult) {
        if result.on_fail != OnFail::Fail || result.outcome == CheckOutcome::Passed {
            return;
        }
        let name = &result.name;
        // A recheck takes over the result of a gate that it does not run. That is no new failure.
        let fails_again = if result.taken_from.is_some() {
            self.failed_twice.as_ref() == Some(name)
        } else {
            self.failed_last.contains(name)
        };
        if fails_again {
            self.failing_again.get_or_insert_with(|| name.clone());
        }
        self.failing.push(name.clone());
    }

    pub(crate) fn note_changed_settings(&mut self) {
        self.changed_settings = true;
    }

    pub(crate) fn change_state(&mut self, change: &StateChanged) {
        self.had += u32::from(change.auto_retry);
        self.failure = change.failure;
        if change.starts_run() {
            self.changed_settings = false;
        }
        if change.to == TaskState::Verifying {
            self.failing.clear();
            self.failing_again = None;
        } else if change.from == TaskState::Verifying {
            self.take_verdict(change.to);
        }
    }

    /// Takes in how the checks ended. Those that came to no verdict change nothing.
    fn take_verdict(&mut self, state: TaskState) {
        if matches!(
            state,
            TaskState::Failed | TaskState::Passed | TaskState::NeedsReview
        ) {
            self.failed_twice = self.failing_again.take();
            self.failed_last = std::mem::take(&mut self.failing);
        }
    }

    /// The state of the task cannot be read, so nothing says that a retry would help.
    pub(crate) fn lose_state(&mut self) {
        self.failure = None;
    }

    /// The gate that failed twice in a row, if the task stopped because of it.
    fn same_gate(&self) -> Option<&String> {
        { self.failed_twice.as_ref() }.filter(|_| self.failure == Some(Failure::Check))
    }

    /// The next retry of a task that stopped at `stopped`, if one comes.
    pub(crate) fn next(&self, stopped: SystemTime) -> Option<NextStart> {
        let rule = self.rule.as_ref()?;
        let failure = self.failure.filter(|_| !self.changed_settings)?;
        if self.had >= rule.max || !rule.on.contains(&failure) || self.same_gate().is_some() {
            return None;
        }
        Some(NextStart {
            at: stopped.checked_add(rule.wait_after(self.had))?,
            why: StartReason::AutoRetry,
        })
    }

    /// What a person is told, or `None` for a task that is never retried by itself.
    #[must_use]
    pub fn report(&self) -> Option<AutoRetryReport> {
        let rule = self.rule.as_ref().filter(|rule| !rule.is_off())?;
        Some(AutoRetryReport {
            had: self.had,
            left: rule.max.saturating_sub(self.had),
            same_gate: self.same_gate().cloned(),
        })
    }
}

impl AutoRetryReport {
    /// How many of them there were, and why no more come if a gate decided that.
    #[must_use]
    pub fn describe(&self) -> String {
        let of = format!("{} of {}", self.had, self.had.saturating_add(self.left));
        match &self.same_gate {
            Some(gate) => format!("{of}, no more because {gate:?} failed twice in a row"),
            None => of,
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::Duration;

    use super::{AutoRetries, Failure, RetryRule};

    /// After a gate has failed twice.
    pub(crate) fn sample_retries() -> AutoRetries {
        AutoRetries {
            rule: Some(RetryRule {
                max: 2,
                wait: Duration::from_mins(1),
                on: vec![Failure::Check, Failure::Agent],
            }),
            had: 1,
            failure: Some(Failure::Check),
            failing: vec!["lint".to_owned()],
            failing_again: Some("lint".to_owned()),
            failed_last: vec!["test".to_owned()],
            failed_twice: Some("test".to_owned()),
            changed_settings: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{AutoRetryReport, Failure, RetryRule};
    use crate::check::event::samples::sample_result;
    use crate::config::OnFail;
    use crate::config::event::samples::sample_config;
    use crate::event::{
        CheckOutcome, CheckResult, ConfigRecorded, Event, HeardOfRefs, RefChange, RefsChanged,
        StateChanged,
    };
    use crate::next_start::{NextStart, StartReason};
    use crate::store::fixture::{created, recorded};
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    /// The events of a task that can be retried `max` times.
    struct Told(Vec<Event>);

    impl Told {
        fn new(max: u32) -> Self {
            let mut told = Self(vec![Event::TaskCreated(created("nook/1"))]);
            told.configure(RetryRule {
                max,
                wait: Duration::from_secs(60),
                on: vec![Failure::Check, Failure::Agent],
            });
            told
        }

        fn configure(&mut self, retry: RetryRule) {
            self.0.push(Event::ConfigRecorded(ConfigRecorded {
                retry,
                ..sample_config()
            }));
        }

        fn task(&self) -> Task {
            let events = recorded(self.0.clone());
            { events.iter() }.fold(None, Task::after).unwrap()
        }

        fn fire(&mut self, trigger: Trigger) {
            self.end(trigger, None);
        }

        fn end(&mut self, trigger: Trigger, failure: Option<Failure>) {
            let change = StateChanged::new(self.task().state, trigger, "test".to_owned()).unwrap();
            let failure = failure.or(change.failure);
            self.0
                .push(Event::StateChanged(change.with_failure(failure)));
        }

        fn result(&mut self, name: &str, outcome: CheckOutcome, on_fail: OnFail) {
            self.0.push(Event::CheckResult(CheckResult {
                name: name.to_owned(),
                outcome,
                on_fail,
                taken_from: None,
                ..sample_result()
            }));
        }

        /// The agent ends well, and then the gates `failing` fail.
        fn check(&mut self, failing: &[&str]) {
            if self.task().state == TaskState::Preparing {
                self.fire(Trigger::PreparationSucceeded);
            }
            if self.task().state == TaskState::Running {
                self.fire(Trigger::AgentSucceeded);
            }
            self.result("fmt", CheckOutcome::Passed, OnFail::Fail);
            for gate in failing {
                self.result(gate, CheckOutcome::Failed, OnFail::Fail);
            }
            self.fire(if failing.is_empty() {
                Trigger::ChecksPassed
            } else {
                Trigger::CheckFailed
            });
        }

        /// The agent runs and fails.
        fn fail(&mut self, failure: Option<Failure>) {
            self.fire(Trigger::PreparationSucceeded);
            self.end(Trigger::AgentFailed, failure);
        }

        /// After how many seconds the next retry comes. Every event is at the epoch.
        fn next(&self) -> Option<u64> {
            let NextStart { at, why } = self.task().next_start()?;
            assert_eq!(why, StartReason::AutoRetry);
            Some(at.duration_since(UNIX_EPOCH).unwrap().as_secs())
        }

        fn report(&self) -> AutoRetryReport {
            self.task().retries.report().unwrap()
        }
    }

    #[test]
    fn a_task_is_retried_until_its_limit_and_waits_longer_each_time() {
        let mut told = Told::new(2);
        told.check(&["a"]);
        assert_eq!(told.next(), Some(60));
        assert_eq!(told.report().describe(), "0 of 2");
        told.fire(Trigger::AutoRetry);
        assert_eq!(told.next(), None, "it runs");
        told.check(&["b"]);
        assert_eq!(told.next(), Some(120));
        told.fire(Trigger::AutoRetryAtLimit);
        told.fire(Trigger::SlotFreed);
        told.check(&["c"]);
        assert_eq!(told.next(), None);
        assert_eq!((told.report().had, told.report().left), (2, 0));

        // The user starts it again, which gives it no new retries.
        told.fire(Trigger::Retry);
        told.check(&["d"]);
        assert_eq!(told.next(), None);
        assert_eq!(told.report().describe(), "2 of 2");
    }

    #[test]
    fn only_a_failure_that_the_rule_names_is_retried() {
        for (failure, next) in [
            (Some(Failure::Agent), Some(60)),
            (Some(Failure::Timeout), None),
            (None, None),
        ] {
            let mut told = Told::new(1);
            told.fail(failure);
            assert_eq!(told.next(), next, "{failure:?}");
        }
        let mut off = Told::new(0);
        off.check(&["a"]);
        assert_eq!(off.next(), None);
        assert_eq!(off.task().retries.report(), None);
    }

    #[test]
    fn a_task_keeps_the_rule_that_it_started_with() {
        let mut told = Told::new(0);
        told.configure(RetryRule {
            max: 5,
            ..RetryRule::default()
        });
        told.check(&["a"]);
        assert_eq!(told.next(), None);
    }

    #[test]
    fn a_gate_that_fails_twice_in_a_row_ends_the_retries() {
        let mut told = Told::new(9);
        told.check(&["a", "b"]);
        told.fire(Trigger::AutoRetry);
        told.check(&["b", "c"]);
        assert_eq!(told.next(), None);
        let report = told.report();
        assert_eq!(report.same_gate.as_deref(), Some("b"));
        assert_eq!(
            report.describe(),
            "1 of 9, no more because \"b\" failed twice in a row"
        );

        // After a retry of the user, another gate is another failure.
        told.fire(Trigger::Retry);
        told.check(&["a"]);
        assert_eq!(told.next(), Some(120));
        assert_eq!(told.report().same_gate, None);
    }

    #[test]
    fn a_result_that_a_recheck_takes_over_is_no_second_failure() {
        let recheck = |told: &mut Told| {
            told.fire(Trigger::Recheck);
            told.0.push(Event::CheckResult(CheckResult {
                name: "a".to_owned(),
                outcome: CheckOutcome::Failed,
                on_fail: OnFail::Fail,
                taken_from: Some(1),
                ..sample_result()
            }));
            told.fire(Trigger::CheckFailed);
        };
        let mut told = Told::new(9);
        told.check(&["a", "slow"]);
        recheck(&mut told);
        assert_eq!(told.next(), Some(60));
        // It is still the failure that the next one is compared with.
        told.fire(Trigger::AutoRetry);
        told.check(&["a"]);
        assert_eq!(told.report().same_gate.as_deref(), Some("a"));
        recheck(&mut told);
        assert_eq!(told.report().same_gate.as_deref(), Some("a"));
    }

    #[test]
    fn a_run_that_changed_a_git_setting_is_not_retried_whatever_else_failed() {
        for (name, next) in [("core.hooksPath", None), ("refs/heads/other", Some(60))] {
            let mut told = Told::new(9);
            told.fail(Some(Failure::Agent));
            told.0.push(Event::RefsChanged(RefsChanged {
                changes: vec![RefChange {
                    name: name.to_owned(),
                    old: None,
                    new: Some("new".to_owned()),
                }],
                pulled: Vec::new(),
                heard: HeardOfRefs::NoChange,
            }));
            assert_eq!(told.next(), next, "{name}");
            told.fire(Trigger::Retry);
            told.fail(Some(Failure::Agent));
            assert_eq!(told.next(), Some(60), "{name}: the next run");
        }
    }

    #[test]
    fn a_failed_agent_between_two_failures_of_a_gate_does_not_make_them_new() {
        let mut told = Told::new(9);
        told.check(&["a"]);
        told.fire(Trigger::AutoRetry);
        told.fail(Some(Failure::Agent));
        assert_eq!(told.next(), Some(120));
        told.fire(Trigger::AutoRetry);
        told.check(&["a"]);
        assert_eq!(told.next(), None);

        // The agent failing is another failure than that of the gate.
        told.fire(Trigger::Retry);
        told.fail(Some(Failure::Agent));
        assert_eq!(told.next(), Some(240));
        assert_eq!(told.report().same_gate, None);
    }

    #[test]
    fn checks_that_passed_or_were_not_finished_are_no_failure_of_a_gate() {
        let mut told = Told::new(9);
        told.check(&["a"]);
        told.fire(Trigger::Recheck);
        told.check(&[]);
        told.fire(Trigger::Talk);
        told.check(&["a"]);
        assert_eq!(told.next(), Some(60), "it passed in between");

        let mut told = Told::new(9);
        told.fire(Trigger::PreparationSucceeded);
        told.fire(Trigger::AgentSucceeded);
        told.result("a", CheckOutcome::Failed, OnFail::Fail);
        told.fire(Trigger::Interrupted);
        assert_eq!(told.next(), None);
        told.fire(Trigger::Recheck);
        told.check(&["a"]);
        assert_eq!(told.next(), Some(60), "the first checks had no verdict");
    }

    #[test]
    fn a_gate_that_only_asks_for_a_review_does_not_count() {
        let mut told = Told::new(9);
        for _ in 0..2 {
            told.fire(match told.task().state {
                TaskState::Failed => Trigger::AutoRetry,
                _ => Trigger::PreparationSucceeded,
            });
            if told.task().state == TaskState::Preparing {
                told.fire(Trigger::PreparationSucceeded);
            }
            told.fire(Trigger::AgentSucceeded);
            told.result("review", CheckOutcome::Failed, OnFail::Review);
            told.fire(Trigger::CheckFailed);
        }
        assert_eq!(told.next(), Some(120));
    }

    #[test]
    fn what_the_user_does_takes_the_next_retry_away_unless_nothing_happened() {
        for trigger in [Trigger::Drop, Trigger::Clean, Trigger::Merge, Trigger::Talk] {
            let mut told = Told::new(9);
            told.check(&["a"]);
            told.fire(trigger);
            assert_eq!(told.next(), None, "{trigger}");
        }

        let mut told = Told::new(9);
        told.check(&["a"]);
        let Some(Event::StateChanged(stop)) = told.0.last().cloned() else {
            panic!("the last event is the failure");
        };
        for _ in 0..2 {
            told.fire(Trigger::Talk);
            let back = StateChanged::back_to(stop.clone());
            told.0.push(Event::StateChanged(back));
            assert_eq!(told.next(), Some(60));
        }
    }

    #[test]
    fn a_task_whose_state_cannot_be_read_is_not_retried() {
        let mut told = Told::new(9);
        told.check(&["a"]);
        let mut task = told.task();
        assert!(task.next_start().is_some());
        task.lose_state("unknown".to_owned());
        assert_eq!(task.next_start(), None);
    }
}
