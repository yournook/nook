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
    /// How many it had. Nothing sets this back, also not a retry of the user, but one that the user
    /// [took over](Self::take_over) is none of them.
    had: u32,
    /// How the task stopped.
    stop: Stop,
    /// How it had stopped before its last run. All of it holds again if that run brings the task
    /// back to where it was.
    before: Stop,
    /// Whether Nook began the last run by itself. That run can still wait to start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    began_last: bool,
    /// Whether a lead began the last run by itself, until that ends. It is none of these retries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_lead: bool,
}

/// What the way in which a task stopped says about its next retry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stop {
    /// Why it stopped, if its agent could fix that. Any other change of the state, such as one
    /// by the user, takes it away, and the next retry with it.
    failure: Option<Failure>,
    /// The gates that failed the task since its checks began last.
    failing: Vec<String>,
    /// Those of them that had also failed before, and ran again since.
    failing_again: Vec<String>,
    /// Those of the last checks that came to a verdict.
    failed_last: Vec<String>,
    /// Those that failed the last checks and also the ones before.
    failed_twice: Vec<String>,
    /// Whether a protected Git setting changed in this run. The user has to look at that,
    /// whatever else went wrong.
    changed_settings: bool,
    /// Whether commits of a person were taken over since an agent began last. The person works on
    /// the task then, so no agent starts by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_hand: bool,
}

/// The automatic retries of a task, for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRetryReport {
    /// How many the task had.
    pub had: u32,
    /// How many its settings still allow. None of them starts after `same_gate`, nor after commits
    /// of a person were taken over, until somebody starts the agent.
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

    /// The change that starts the run of a lead comes next.
    pub(crate) fn note_lead(&mut self) {
        self.by_lead = true;
    }

    /// Whether a lead began the run that has not ended yet.
    pub(crate) fn by_lead(&self) -> bool {
        self.by_lead
    }

    pub(crate) fn change_state(&mut self, change: &StateChanged) {
        self.by_lead &= !change.to.is_finished();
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
            self.stop.take_verdict(change.to);
        }
    }

    /// The state of the task cannot be read, so nothing says that a retry would help.
    pub(crate) fn lose_state(&mut self) {
        self.stop.failure = None;
    }

    /// Why the task stopped, if its agent could fix that.
    pub(crate) fn failure(&self) -> Option<Failure> {
        self.stop.failure
    }

    /// Whether a protected Git setting changed in the last run, so that a person has to look first.
    pub(crate) fn changed_settings(&self) -> bool {
        self.stop.changed_settings
    }

    /// Whether commits of a person were taken over and no agent has begun since.
    pub(crate) fn by_hand(&self) -> bool {
        self.stop.by_hand
    }

    /// Whether a gate already failed the checks that run now.
    pub(crate) fn gate_failed(&self) -> bool {
        !self.stop.failing.is_empty()
    }

    /// The automatic retry that still waits to start is a run of the user from now on.
    pub(crate) fn take_over(&mut self) {
        self.had = self.had.saturating_sub(1);
        self.began_last = false;
    }

    /// Whether the last run of the task is an automatic retry.
    pub(crate) fn began_last(&self) -> bool {
        self.began_last
    }

    /// The first gate that failed twice in a row, if the task stopped because of it.
    fn same_gate(&self) -> Option<&String> {
        { self.stop.failed_twice.first() }.filter(|_| self.failure() == Some(Failure::Check))
    }

    /// The next retry of a task that stopped at `stopped`, if one comes.
    pub(crate) fn next(&self, stopped: SystemTime) -> Option<NextStart> {
        let rule = self.rule.as_ref()?;
        let needs_person = self.stop.changed_settings || self.stop.by_hand;
        let failure = self.failure().filter(|_| !needs_person)?;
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

impl Stop {
    /// Takes in how the checks ended. Those that came to no verdict change nothing.
    fn take_verdict(&mut self, state: TaskState) {
        if matches!(
            state,
            TaskState::Failed | TaskState::Passed | TaskState::NeedsReview
        ) {
            self.failed_twice = std::mem::take(&mut self.failing_again);
            self.failed_last = std::mem::take(&mut self.failing);
        }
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

    use super::{AutoRetries, Failure, RetryRule, Stop};
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};

    /// The task 1, whose first run failed because of a gate.
    pub(crate) fn will_be_retried() -> Task {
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

    /// After a gate has failed twice.
    pub(crate) fn sample_retries() -> AutoRetries {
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
            by_lead: false,
        }
    }
}

#[cfg(test)]
mod tests;
