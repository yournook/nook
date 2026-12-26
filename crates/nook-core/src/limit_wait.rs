//! A task whose agent stopped at a limit of its plan waits until that is over, and Nook resumes it.
//!
//! All of it is derived from the events of the task, like its [automatic
//! retries](crate::retry::auto), so a daemon that starts later finds the same. It needs no
//! `[retry]`, and is no automatic retry.
//!
//! Nook resumes the task only if it knows when the limit is over. If the agent stops at a limit
//! again after such a resume, there has to be a later end. Otherwise the task would go around in
//! circles, so it waits for a person then.

pub(crate) mod event;

use std::fmt;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, unix_millis};
use crate::next_start::{NextStart, StartReason};

/// How long after the end of the limit the task is resumed. The clock of this machine can be ahead
/// of that of the provider. A task that is resumed too early stops at the same limit again, and
/// then waits for a person.
const MARGIN: Duration = Duration::from_mins(1);

/// What a change of the state has to do with the limit of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitStep {
    /// The agent stopped at the limit of the change, and Nook may resume the task once that is
    /// over. The Git settings were compared after the run, and a change of them is recorded before
    /// this.
    Waits,
    /// Nook started this run by itself, because the limit was over.
    Over,
}

/// Why Nook does not resume a task by itself whose agent stopped at a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoResume {
    /// The agent did not say when the limit is over.
    TimeUnknown,
    /// Nook had resumed it after a limit, and the agent stopped at one that was to be over by
    /// then.
    SameLimit,
    /// The agent changed a protected Git setting, which a person has to look at.
    SettingsChanged,
    /// A person does not want it.
    Declined,
}

/// What decides whether and when Nook resumes a task after a limit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitWait {
    /// What comes after the limit at which the agent stopped, if that is how the task ended.
    plan: Option<Plan>,
    /// What it was before the last run. It holds again if that run brings the task back to where
    /// it was.
    before: Option<Plan>,
    /// The end of the limit after which Nook began the last run by itself, if it did.
    #[serde(with = "unix_millis::optional")]
    began_after: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Plan {
    /// Nook resumes the task after this end of the limit.
    After(#[serde(with = "unix_millis")] SystemTime),
    /// It does not.
    Never(NoResume),
}

impl fmt::Display for NoResume {
    /// For a person: `no resume by itself: you turned that off`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match self {
            Self::TimeUnknown => "the end of the limit is not known",
            Self::SameLimit => "it stopped at the same limit again",
            Self::SettingsChanged => "a protected Git setting changed",
            Self::Declined => "you turned that off",
        };
        write!(f, "no resume by itself: {why}")
    }
}

impl LimitWait {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Takes in a change of the state that was recorded at `at`.
    pub(crate) fn change_state(&mut self, change: &StateChanged, at: SystemTime) {
        if change.goes_back() {
            // If its conversation is gone, the user is asked whether to retry the task.
            self.plan = self.before.take().filter(|_| !change.conversation_gone);
            return;
        }
        let plan = self.plan.take();
        if change.starts_run() {
            self.began_after = match plan {
                Some(Plan::After(end)) if change.limit_step == Some(LimitStep::Over) => Some(end),
                _ => None,
            };
            self.before = plan;
        }
        if change.limit_step == Some(LimitStep::Waits) {
            let end = change.usage_limit.and_then(|limit| limit.ends_at);
            self.plan = Some(self.plan_after(end, at));
        }
    }

    /// What comes after a limit that is over at `end`, at which the agent stopped at `at`.
    fn plan_after(&self, end: Option<SystemTime>, at: SystemTime) -> Plan {
        match end {
            None => Plan::Never(NoResume::TimeUnknown),
            // Either tells it, also if the clock was set back since.
            Some(end)
                if self
                    .began_after
                    .is_some_and(|last| end <= last || end <= at) =>
            {
                Plan::Never(NoResume::SameLimit)
            }
            Some(end) => Plan::After(end),
        }
    }

    /// A person does not want the task to be resumed by itself.
    pub(crate) fn decline(&mut self) {
        self.plan = Some(Plan::Never(NoResume::Declined));
    }

    /// The state of the task cannot be read, so nothing says that it still waits for the limit.
    pub(crate) fn lose_state(&mut self) {
        self.plan = None;
    }

    /// When Nook resumes the task, if it does.
    pub(crate) fn next(&self) -> Option<NextStart> {
        match self.plan? {
            Plan::After(end) => Some(NextStart {
                at: end.checked_add(MARGIN)?,
                why: StartReason::LimitOver,
            }),
            Plan::Never(_) => None,
        }
    }

    /// Why it does not, if the agent stopped at a limit and that is so.
    pub(crate) fn never(&self) -> Option<NoResume> {
        match self.plan? {
            Plan::After(_) => None,
            Plan::Never(why) => Some(why),
        }
    }

    /// Whether the task ended because its agent stopped at a limit.
    pub(crate) fn has_stopped(&self) -> bool {
        self.plan.is_some()
    }

    /// Whether Nook began the last run of the task because a limit was over.
    pub(crate) fn began_last(&self) -> bool {
        self.began_after.is_some()
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{LimitWait, NoResume, Plan};
    use crate::event::{Event, StateChanged};
    use crate::store::fixture::{change, created, recorded};
    use crate::task::event::samples::sample_limit;
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    /// The task stopped at another limit after a resume.
    pub(crate) fn sample_limit_wait() -> LimitWait {
        let end = UNIX_EPOCH + Duration::from_millis(1_700_010_000_123);
        LimitWait {
            plan: Some(Plan::After(end)),
            before: Some(Plan::Never(NoResume::TimeUnknown)),
            began_after: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
        }
    }

    /// The task 1, whose agent stopped at a limit that is over at `end`.
    pub(crate) fn waits_for_limit(end: SystemTime) -> Task {
        Task {
            reason: "usage limit".to_owned(),
            limit_wait: LimitWait {
                plan: Some(Plan::After(end)),
                ..LimitWait::default()
            },
            ..task(TaskState::Error)
        }
    }

    /// The task 1, whose agent stopped at a limit, after Nook started it again with `trigger`.
    pub(crate) fn begins_again(trigger: Trigger) -> Task {
        let stop = StateChanged {
            usage_limit: Some(sample_limit()),
            ..change(TaskState::Running, TaskState::Error, "usage limit")
        };
        let again = StateChanged::new(TaskState::Error, trigger, "it is over".to_owned());
        let events = recorded([
            Event::TaskCreated(created("nook/1")),
            Event::StateChanged(stop.waiting_for_limit(true)),
            Event::StateChanged(again.unwrap()),
        ]);
        events.iter().fold(None, Task::after).unwrap()
    }
}

#[cfg(test)]
mod tests;
