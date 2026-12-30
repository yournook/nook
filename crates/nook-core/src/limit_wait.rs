//! A task whose agent stopped at a limit of its plan waits until that is over, and Nook resumes it.
//!
//! All of it is derived from the events of the task, like its [automatic
//! retries](crate::retry::auto), so a daemon that starts later finds the same. It needs no
//! `[retry]`, and is no automatic retry.
//!
//! Nook resumes the task only if it knows when the limit is over. If the agent stops at a limit
//! again after such a resume, there has to be a later end. Otherwise the task would go around in
//! circles, so it waits for a person then.
//!
//! An agent can also name a later end each time, and each of them soon, or over already when it is
//! recorded. So Nook starts a task at most [`MAX_STARTS`] times in a row without getting further. A
//! start got further if the next one comes at least [`FAR`] after its agent began: the agent worked
//! that long, or the task really waited. Only the clock of Nook counts for that, and nothing that the
//! agent says. A clock that is set forward by as much allows that many starts again, once.
//!
//! All that begins anew only when a person starts the agent, because they looked at the task then.
//! An automatic retry in between changes nothing about it.
//!
//! A start that never came to its agent, for example because the daemon was killed during the setup,
//! says nothing about the limit. The task [waits as before](start), and Nook tries again after a
//! while. Such a start got no further, however long it took.

pub(crate) mod event;
pub(crate) mod start;

use std::fmt;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, unix_millis};
use crate::next_start::{NextStart, StartReason};
use crate::task::TaskState;

/// How long after the end of the limit the task is resumed. The clock of this machine can be ahead
/// of that of the provider. A task that is resumed too early stops at the same limit again, and
/// then waits for a person.
const MARGIN: Duration = Duration::from_mins(1);

/// How often in a row Nook starts a task after a limit without getting further.
const MAX_STARTS: u32 = 3;

/// How long after the agent of a start began the next one has to come, so that the task got further.
/// The limits that a plan usually has are hours apart.
const FAR: Duration = Duration::from_hours(1);

/// How long Nook waits after the first start in a row that did not come to its agent. The machine
/// may just have been busy.
const SOON: Duration = Duration::from_mins(5);

/// How long it waits after a later one, so that a person can make room on a full disk, for example.
const LATER: Duration = Duration::from_hours(1);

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
    /// That run ended before its agent started, and nobody stopped it. So Nook may try again.
    StillWaits,
}

/// Why Nook does not resume a task by itself whose agent stopped at a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoResume {
    /// The agent did not say when the limit is over, or named a time that no clock gets to.
    TimeUnknown,
    /// Nook had resumed it after a limit, and the agent stopped at one that ends no later.
    SameLimit,
    /// Nook had started it several times in a row, and each time the agent stopped at another limit
    /// soon, or did not even start.
    NoProgress,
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
    /// Whether Nook began the last run because a limit was over.
    began_last: bool,
    #[serde(flatten)]
    count: Count,
    /// What it was before the last run, if Nook began that because a limit was over and no person
    /// has taken it over. It holds again if the run brings the task back to where it was: the run
    /// did not get as far as its agent then, and that is not because of the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    count_before: Option<Count>,
}

/// What Nook did after earlier limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Count {
    /// The end of the last limit after which Nook began a run, unless a person has begun one since.
    /// An automatic retry is not one of a person.
    #[serde(with = "unix_millis::optional")]
    began_after: Option<SystemTime>,
    /// How many runs in a row Nook began like that without getting further.
    starts: u32,
    /// When the next one has to come at the earliest, so that the last one got further. `None` if
    /// its agent has not started.
    #[serde(with = "unix_millis::optional")]
    far_from: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Plan {
    /// Nook resumes the task after this end of the limit.
    After(#[serde(with = "unix_millis")] SystemTime),
    /// It did after `end`, but the agent did not start. It tries again at `at`.
    Again {
        #[serde(rename = "end_ms", with = "unix_millis")]
        end: SystemTime,
        #[serde(rename = "at_ms", with = "unix_millis")]
        at: SystemTime,
    },
    /// It does not.
    Never(NoResume),
}

impl fmt::Display for NoResume {
    /// For a person: `no resume by itself: you turned that off`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no resume by itself: ")?;
        match self {
            Self::TimeUnknown => f.write_str("the end of the limit is not known"),
            Self::SameLimit => f.write_str("it stopped at the same limit again"),
            Self::NoProgress => write!(f, "it got no further in {MAX_STARTS} starts"),
            Self::SettingsChanged => f.write_str("a protected Git setting changed"),
            Self::Declined => f.write_str("you turned that off"),
        }
    }
}

impl LimitWait {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Takes in a change of the state that was recorded at `at`. A run that a lead begins is `by_lead`.
    pub(crate) fn change_state(&mut self, change: &StateChanged, by_lead: bool, at: SystemTime) {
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
            self.begin_run(change, by_lead, at, plan);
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

    /// Takes in a change that starts a run at `at`, before which the task had this `plan`.
    fn begin_run(
        &mut self,
        change: &StateChanged,
        by_lead: bool,
        at: SystemTime,
        plan: Option<Plan>,
    ) {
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
        } else if !change.is_by_nook() && !by_lead && change.to != TaskState::Verifying {
            // A run of the checks alone does not say that a person looked at the task: Nook also
            // updates one by itself, and no agent goes on in either.
            self.begin_by_person();
        }
    }

    /// The run that begins, or that still waits to start, is one of a person. So they looked at the
    /// task, and what Nook did after earlier limits does not count anymore.
    pub(crate) fn begin_by_person(&mut self) {
        (self.count, self.count_before) = (Count::default(), None);
    }

    /// What comes after a limit that is over at `end`, which was recorded at `at`. The agent can have
    /// stopped there long before that, so `at` does not tell whether it is a new one.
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

    /// What comes after a start that did not come to its agent, which was recorded at `at`. Nook had
    /// begun it after the `end` of a limit.
    fn plan_again(&self, end: SystemTime, at: SystemTime) -> Plan {
        if self.count.starts >= MAX_STARTS {
            return Plan::Never(NoResume::NoProgress);
        }
        let wait = if self.count.starts == 1 { SOON } else { LATER };
        Plan::Again { end, at: at + wait }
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
        let at = match self.plan? {
            Plan::After(end) => end.checked_add(MARGIN)?,
            Plan::Again { at, .. } => at,
            Plan::Never(_) => return None,
        };
        let why = StartReason::LimitOver;
        Some(NextStart { at, why })
    }

    /// Why it does not, if the agent stopped at a limit and that is so.
    pub(crate) fn never(&self) -> Option<NoResume> {
        match self.plan? {
            Plan::After(_) | Plan::Again { .. } => None,
            Plan::Never(why) => Some(why),
        }
    }

    /// Whether Nook began the last run of the task because a limit was over.
    pub(crate) fn began_last(&self) -> bool {
        self.began_last
    }

    /// Like [`began_last`](Self::began_last), but not once a person has taken that run over.
    pub(crate) fn began_by_itself(&self) -> bool {
        self.began_last && self.count.began_after.is_some()
    }
}

impl Plan {
    /// The end of the limit after which Nook resumes the task, if it does.
    fn end(self) -> Option<SystemTime> {
        match self {
            Self::After(end) | Self::Again { end, .. } => Some(end),
            Self::Never(_) => None,
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{Count, LimitWait, Plan};
    use crate::event::{Event, StateChanged};
    use crate::store::fixture::{change, created, recorded};
    use crate::task::event::samples::sample_limit;
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    /// The task stopped at another limit after a resume, which had been tried twice.
    pub(crate) fn sample_limit_wait() -> LimitWait {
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
