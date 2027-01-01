//! A task whose agent stopped at a limit of its plan waits until that is over, and Nook resumes it.
//!
//! All of it is derived from the events of the task, so a daemon that starts later finds the same.
//! It needs no `[retry]`, and is no automatic retry.
//!
//! So that a task does not go around in circles, Nook does not resume it after a limit that ends no
//! later than the last one, and starts it at most [`MAX_STARTS`] times in a row without getting
//! further. A start got further if the next one comes at least [`FAR`] after its agent began. Only
//! the clock of Nook counts for that, and nothing that the agent says.
//!
//! All that begins anew only when a person starts the agent, because they looked at the task then.
//! An automatic retry in between changes nothing about it.
//!
//! A start that never came to its agent, for example because the daemon was killed during the
//! setup, says nothing about the limit, so Nook tries again after a while. Such a start got no
//! further, however long it took.

use std::fmt;
use std::time::{Duration, SystemTime};

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, unix_millis};
use crate::next_start::{NextStart, StartReason};
use crate::task::TaskState;

pub mod event;

/// The clock of this machine can be ahead of that of the provider. A task that is resumed too early
/// stops at the same limit again, and then waits for a person.
const MARGIN: Duration = Duration::from_mins(1);

const MAX_STARTS: u32 = 3;

/// The limits that a plan usually has are hours apart.
const FAR: Duration = Duration::from_hours(1);

/// After the first start in a row that did not come to its agent. The machine may just have been
/// busy.
const SOON: Duration = Duration::from_mins(5);

/// After a later one, so that a person can make room on a full disk, for example.
const LATER: Duration = Duration::from_hours(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitStep {
    /// Nook may resume the task once the limit of the change is over. The Git settings were
    /// compared after the run, and a change of them is recorded before this.
    Waits,
    /// Nook started this run by itself, because the limit was over.
    Over,
    /// That run ended before its agent started, and nobody stopped it. So Nook may try again.
    StillWaits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoResume {
    /// The agent did not say when the limit is over, or named a time that no clock gets to.
    TimeUnknown,
    /// After a resume, the agent stopped at a limit that ends no later.
    SameLimit,
    /// After several starts in a row, the agent stopped at another limit soon, or did not even
    /// start.
    NoProgress,
    /// The agent changed a protected Git setting, which a person has to look at.
    SettingsChanged,
    Declined,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitWait {
    /// This is `None` if the task did not end at a limit.
    plan: Option<Plan>,
    /// This holds again if the last run brings the task back to where it was.
    before: Option<Plan>,
    /// Because a limit was over.
    began_last: bool,
    #[serde(flatten)]
    count: Count,
    /// This is there if Nook began the last run because a limit was over and no person has taken it
    /// over. It holds again if the run does not get as far as its agent, because that has nothing
    /// to do with the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    count_before: Option<Count>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Count {
    /// The end of the last limit after which Nook began a run, unless a person has begun one since.
    /// An automatic retry is not one of a person.
    #[serde(with = "unix_millis::optional")]
    began_after: Option<SystemTime>,
    /// In a row and without getting further.
    starts: u32,
    /// The last start got further if the next one does not come before this. `None` if its agent
    /// has not started.
    #[serde(with = "unix_millis::optional")]
    far_from: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Plan {
    /// The end of the limit.
    After(#[serde(with = "unix_millis")] SystemTime),
    /// The agent did not start after `end`, so Nook tries again at `at`.
    Again {
        #[serde(rename = "end_ms", with = "unix_millis")]
        end: SystemTime,
        #[serde(rename = "at_ms", with = "unix_millis")]
        at: SystemTime,
    },
    Never(NoResume),
}

impl fmt::Display for NoResume {
    /// For a person: `no resume by itself: you turned that off`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match self {
            Self::TimeUnknown => say!("the end of the limit is not known").to_owned(),
            Self::SameLimit => say!("it stopped at the same limit again").to_owned(),
            Self::NoProgress => say!("it got no further in {starts} starts", starts = MAX_STARTS),
            Self::SettingsChanged => say!("a protected Git setting changed").to_owned(),
            Self::Declined => say!("you turned that off").to_owned(),
        };
        f.write_str(&say!("no resume by itself: {why}", why))
    }
}

impl LimitWait {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn change_state(&mut self, change: &StateChanged, at: SystemTime) {
        if change.asks_to_solve() {
            // Whoever began the run before is still the one who did, and that one goes on.
            return;
        }
        if change.goes_back() {
            // If its conversation is gone, the user is asked whether to retry the task.
            self.plan = self.before.take().filter(|_| !change.conversation_gone);
            self.count = self.count_before.take().unwrap_or(self.count);
            return;
        }
        let plan = self.plan.take();
        if change.starts_run() {
            self.begin_run(change, at, plan);
        }
        // The task can have waited for its slot since it was started.
        if change.to == TaskState::Running && self.began_last {
            self.count.far_from = at.checked_add(FAR);
        }
        match change.limit_step {
            Some(LimitStep::Waits) => {
                let end = change.usage_limit.and_then(|limit| limit.ends_at);
                self.plan = Some(self.plan_after(end, at));
            }
            Some(LimitStep::StillWaits) => {
                self.count.far_from = None;
                self.plan = self.count.began_after.map(|end| self.plan_again(end, at));
            }
            Some(LimitStep::Over) | None => {}
        }
    }

    /// The task had this `plan` before the run.
    fn begin_run(&mut self, change: &StateChanged, at: SystemTime, plan: Option<Plan>) {
        self.before = plan;
        self.began_last = change.limit_step == Some(LimitStep::Over);
        self.count_before = self.began_last.then_some(self.count);
        if self.began_last {
            let got_further = self.count.far_from.is_some_and(|far| at >= far);
            self.count = Count {
                starts: if got_further {
                    1
                } else {
                    self.count.starts + 1
                },
                began_after: plan.and_then(Plan::end),
                far_from: None,
            };
        } else if !change.is_by_nook() && change.to != TaskState::Verifying {
            // A run of the checks alone does not say that a person looked at the task: Nook also
            // updates one by itself, and no agent goes on in either.
            (self.count, self.count_before) = (Count::default(), None);
        }
    }

    /// The agent can have stopped long before `at`, when that was recorded, so `at` does not tell
    /// whether the limit is a new one.
    fn plan_after(&self, end: Option<SystemTime>, at: SystemTime) -> Plan {
        let known = end.and_then(|end| Some((end, end.checked_add(MARGIN)?)));
        let Some((end, due)) = known else {
            return Plan::Never(NoResume::TimeUnknown);
        };
        if { self.count.began_after }.is_some_and(|last| end <= last) {
            return Plan::Never(NoResume::SameLimit);
        }
        let gets_further = { self.count.far_from }.is_some_and(|far| due.max(at) >= far);
        if self.count.starts >= MAX_STARTS && !gets_further {
            return Plan::Never(NoResume::NoProgress);
        }
        Plan::After(end)
    }

    /// Nook had begun a start after the `end` of a limit, and it did not come to its agent.
    fn plan_again(&self, end: SystemTime, at: SystemTime) -> Plan {
        if self.count.starts >= MAX_STARTS {
            return Plan::Never(NoResume::NoProgress);
        }
        let wait = if self.count.starts == 1 { SOON } else { LATER };
        Plan::Again { end, at: at + wait }
    }

    pub(crate) fn decline(&mut self) {
        self.plan = Some(Plan::Never(NoResume::Declined));
    }

    /// Nothing says anymore that the task still waits for the limit.
    pub fn lose_state(&mut self) {
        self.plan = None;
    }

    pub(crate) fn next(&self) -> Option<NextStart> {
        let at = match self.plan? {
            Plan::After(end) => end.checked_add(MARGIN)?,
            Plan::Again { at, .. } => at,
            Plan::Never(_) => return None,
        };
        let why = StartReason::LimitOver;
        Some(NextStart { at, why })
    }

    pub(crate) fn never(&self) -> Option<NoResume> {
        match self.plan? {
            Plan::After(_) | Plan::Again { .. } => None,
            Plan::Never(why) => Some(why),
        }
    }

    #[must_use]
    pub fn began_last(&self) -> bool {
        self.began_last
    }
}

impl Plan {
    fn end(self) -> Option<SystemTime> {
        match self {
            Self::After(end) | Self::Again { end, .. } => Some(end),
            Self::Never(_) => None,
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{Count, LimitWait, Plan};
    use crate::event::samples::{change, created, recorded};
    use crate::event::{Event, StateChanged};
    use crate::task::event::samples::sample_limit;
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[must_use]
    pub fn sample_limit_wait() -> LimitWait {
        let end = UNIX_EPOCH + Duration::from_millis(1_700_010_000_123);
        let last = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        LimitWait {
            plan: Some(Plan::After(end)),
            before: Some(Plan::Again {
                end: last,
                at: last + Duration::from_mins(6),
            }),
            began_last: true,
            count: Count {
                began_after: Some(last),
                starts: 2,
                far_from: Some(last + Duration::from_mins(66)),
            },
            count_before: None,
        }
    }

    #[must_use]
    pub fn waits_for_limit(end: SystemTime) -> Task {
        Task {
            reason: "usage limit".to_owned(),
            limit_wait: LimitWait {
                plan: Some(Plan::After(end)),
                ..LimitWait::default()
            },
            ..task(TaskState::Error)
        }
    }

    pub fn begins_again(trigger: Trigger) -> Task {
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
