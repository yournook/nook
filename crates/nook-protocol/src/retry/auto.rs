//! All of it is derived from the events of the task. So a daemon that starts later finds the same,
//! and nothing has to be recorded between a failure and the retry.

use std::time::SystemTime;

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::config::OnFail;
use crate::event::{CheckOutcome, CheckResult, StateChanged};
use crate::next_start::{NextStart, StartReason};
use crate::retry::rule::{Failure, RetryRule};
use crate::task::{StoppedBy, TaskState};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRetries {
    /// The one that the task started with. A later one does not reach it.
    rule: Option<RetryRule>,
    /// Nothing sets this back, also not a retry of the user.
    had: u32,
    stop: Stop,
    /// The one before the last run. All of it holds again if that run brings the task back to where
    /// it was.
    before: Stop,
    /// Whether Nook began the last run by itself, which can still wait to start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    began_last: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stop {
    /// Only if its agent could fix that. Any other change of the state, such as one by the user,
    /// takes it away, and the next retry with it.
    failure: Option<Failure>,
    /// The gates that failed since the checks began last.
    failing: Vec<String>,
    /// Those of them that had also failed before, and ran again since.
    failing_again: Vec<String>,
    /// Those of the last checks that came to a verdict.
    failed_last: Vec<String>,
    /// Those that failed the last checks and also the ones before.
    failed_twice: Vec<String>,
    /// The user has to look at a changed protected Git setting, whatever else went wrong.
    changed_settings: bool,
    /// Commits of a person were taken over since an agent began last. The person works on the task
    /// then, so no agent starts by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_hand: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRetryReport {
    pub had: u32,
    /// How many the settings still allow. None starts after `same_gate`, nor after commits of a
    /// person were taken over, until somebody starts the agent.
    pub left: u32,
    /// It failed twice in a row, so no other retry starts.
    pub same_gate: Option<String>,
}

impl AutoRetries {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Only those of the first run count.
    pub(crate) fn keep_rule(&mut self, rule: &RetryRule) {
        self.rule.get_or_insert_with(|| rule.clone());
    }

    pub(crate) fn note_result(&mut self, result: &CheckResult) {
        if result.on_fail != OnFail::Fail || result.outcome == CheckOutcome::Passed {
            return;
        }
        let (name, stop) = (&result.name, &mut self.stop);
        // A recheck takes over the result of a gate that it does not run. That is no new failure.
        let fails_again = if result.taken_from.is_some() {
            stop.failed_twice.contains(name)
        } else {
            stop.failed_last.contains(name)
        };
        if fails_again {
            stop.failing_again.push(name.clone());
        }
        stop.failing.push(name.clone());
    }

    pub(crate) fn note_changed_settings(&mut self) {
        self.stop.changed_settings = true;
    }

    pub(crate) fn note_commits_taken(&mut self) {
        self.stop.by_hand = true;
    }

    pub(crate) fn change_state(&mut self, change: &StateChanged) {
        if change.asks_to_solve() {
            // No gate has ended yet, and whoever began the run before is still the one who did.
            return;
        }
        self.had += u32::from(change.auto_retry);
        if change.starts_run() {
            self.began_last = change.auto_retry;
        }
        if change.goes_back() {
            self.stop = std::mem::take(&mut self.before);
            if change.conversation_gone {
                // The user is asked whether to retry the task.
                self.stop.failure = None;
            }
            if change.back_from.is_some() && self.began_last {
                // Its agent never started.
                self.had = self.had.saturating_sub(1);
            }
            return;
        }
        if change.starts_run() {
            self.before = self.stop.clone();
            self.stop.changed_settings = false;
            // No agent goes on in a run of the checks alone.
            self.stop.by_hand &= change.to == TaskState::Verifying;
        }
        self.stop.failure = change.failure;
        if change.to == TaskState::Verifying {
            self.stop.failing.clear();
            self.stop.failing_again.clear();
        } else if change.from == TaskState::Verifying {
            self.stop.take_verdict(change);
        }
    }

    /// The state cannot be read, so nothing says that a retry would help.
    pub fn lose_state(&mut self) {
        self.stop.failure = None;
    }

    #[must_use]
    pub fn failure(&self) -> Option<Failure> {
        self.stop.failure
    }

    pub(crate) fn changed_settings(&self) -> bool {
        self.stop.changed_settings
    }

    #[must_use]
    pub fn gate_failed(&self) -> bool {
        !self.stop.failing.is_empty()
    }

    /// Whether a gate failed the last checks that came to a verdict.
    pub(crate) fn has_failing_gate(&self) -> bool {
        !self.stop.failed_last.is_empty()
    }

    /// Whether the same gate failed those and also the ones before.
    pub(crate) fn has_failed_twice(&self) -> bool {
        !self.stop.failed_twice.is_empty()
    }

    #[must_use]
    pub fn began_last(&self) -> bool {
        self.began_last
    }

    fn same_gate(&self) -> Option<&String> {
        { self.stop.failed_twice.first() }.filter(|_| self.failure() == Some(Failure::Check))
    }

    /// Whether one would follow if the task stopped now with this `failure`, as far as the retries
    /// know. [`Task::would_be_retried`](crate::task::Task::would_be_retried) knows the rest.
    pub(crate) fn would_follow(&self, failure: Failure) -> bool {
        let needs_person = self.stop.changed_settings || self.stop.by_hand;
        let rule = self.rule.as_ref().filter(|_| !needs_person);
        rule.is_some_and(|rule| self.had < rule.max && rule.on.contains(&failure))
    }

    pub(crate) fn next(&self, stopped: SystemTime) -> Option<NextStart> {
        let rule = self.rule.as_ref()?;
        if !self.would_follow(self.failure()?) || self.same_gate().is_some() {
            return None;
        }
        Some(NextStart {
            at: stopped.checked_add(rule.wait_after(self.had))?,
            why: StartReason::AutoRetry,
        })
    }

    /// `None` for a task that is never retried by itself.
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

impl Stop {
    /// Checks that came to no verdict change nothing. If only the work may be unfinished, no check
    /// failed.
    fn take_verdict(&mut self, change: &StateChanged) {
        let has_verdict = matches!(
            change.to,
            TaskState::Failed | TaskState::Passed | TaskState::NeedsReview
        );
        if has_verdict || change.stopped_by == Some(StoppedBy::AgentTimeout) {
            self.failed_twice = std::mem::take(&mut self.failing_again);
            self.failed_last = std::mem::take(&mut self.failing);
        }
    }
}

impl AutoRetryReport {
    #[must_use]
    pub fn describe(&self) -> String {
        let (count, total) = (self.had, self.had.saturating_add(self.left));
        let of = say!("{count} of {total}", count, total);
        match &self.same_gate {
            Some(gate) => {
                let gate = format!("{gate:?}");
                say!(
                    "{of}, no more because {gate} failed twice in a row",
                    of,
                    gate
                )
            }
            None => of,
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{AutoRetries, Failure, RetryRule, Stop};
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};
    use std::time::Duration;

    #[must_use]
    pub fn will_be_retried() -> Task {
        Task {
            retries: AutoRetries {
                rule: sample_retries().rule,
                stop: Stop {
                    failure: Some(Failure::Check),
                    ..Stop::default()
                },
                ..AutoRetries::default()
            },
            ..task(TaskState::Failed)
        }
    }

    #[must_use]
    pub fn sample_retries() -> AutoRetries {
        AutoRetries {
            rule: Some(RetryRule {
                max: 2,
                wait: Duration::from_mins(1),
                on: vec![Failure::Check, Failure::Agent],
            }),
            had: 1,
            stop: Stop {
                failure: Some(Failure::Check),
                failing: vec!["lint".to_owned()],
                failing_again: vec!["lint".to_owned()],
                failed_last: vec!["test".to_owned()],
                failed_twice: vec!["test".to_owned()],
                changed_settings: true,
                by_hand: true,
            },
            before: Stop {
                failure: Some(Failure::Agent),
                ..Stop::default()
            },
            began_last: true,
        }
    }
}

#[cfg(test)]
mod tests;
