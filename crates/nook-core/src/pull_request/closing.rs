//! What becomes of a task by a rule when its pull request was closed without a merge.
//!
//! The rules read only a label and how the issue of the task was closed, and never the words of
//! anybody. A rule that applies drops the task as a person can. Everything that it cannot tell is
//! for a person, as is a drop that was refused. A drop that did not work for another reason is
//! tried again. What GitHub could not read decides nothing.
//!
//! [`Closing`] says that nobody has decided yet. It begins with the answer of GitHub that names
//! the pull request as closed, and ends when it is open again, when another one takes its place,
//! when the task is closed, and when a person lets the agent do the task again. A conversation or
//! a recheck decides nothing, nor does what Nook starts by itself. Such a start can wait for a slot
//! when the pull request is closed, so [`Task::held_by_rule`] keeps it back until it is clear that no
//! rule drops the task.
//!
//! That a rule dropped a task is in the same event as the new state. So a daemon that is killed
//! has either recorded both or none of it, and then the next one finds the label again.

mod answer;

use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

pub(crate) use self::answer::{Asked, Heard, Verdict, ask, read};
use super::{PullRequestState, PullRequestStatus};
use crate::Error;
use crate::event::{Event, RecordedEvent, StateChanged, unix_millis};
use crate::task::{Task, TaskId};

/// The label on a closed pull request that drops its task.
pub const WONTFIX: &str = "nook: wontfix";

/// Why a rule applies to a closed pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedRule {
    /// The number of the pull request.
    pub pull_request: u64,
    /// The rule.
    #[serde(flatten)]
    pub rule: CloseRule,
    /// The login of who set the label or closed the issue, if GitHub says it.
    pub by: Option<String>,
}

/// A rule about a pull request that was closed without a merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum CloseRule {
    /// The pull request has the label [`WONTFIX`].
    Label,
    /// The issue of the task was closed as not planned.
    IssueNotPlanned {
        /// Its number.
        issue: u64,
    },
}

impl Display for AppliedRule {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "PR #{} was closed, and ", self.pull_request)?;
        match self.rule {
            CloseRule::Label => write!(f, "it has the label \"{WONTFIX}\"")?,
            CloseRule::IssueNotPlanned { issue } => {
                write!(f, "issue #{issue} was closed as not planned")?;
            }
        }
        match (&self.by, self.rule) {
            (Some(by), CloseRule::Label) => write!(f, " from {by}"),
            (Some(by), CloseRule::IssueNotPlanned { .. }) => write!(f, " by {by}"),
            (None, _) => Ok(()),
        }
    }
}

/// The data of [`Event::NotDropped`](crate::event::Event::NotDropped). A rule would drop the
/// task, but Nook left that to a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotDropped {
    /// The rule.
    #[serde(flatten)]
    pub rule: AppliedRule,
    /// Why Nook did not drop the task.
    pub why: String,
    /// Whether the drop was refused, because of something in the worktree of the task. Nook
    /// follows the rule no more then, whoever sets the label or closes the issue again. If not,
    /// it cannot tell only about what this person did.
    #[serde(default)]
    pub refused: bool,
}

impl Display for NotDropped {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write_not_dropped(f, &self.rule, &self.why)
    }
}

fn write_not_dropped(f: &mut Formatter<'_>, rule: &AppliedRule, why: &str) -> fmt::Result {
    write!(f, "not dropped: {rule}, but {why}")
}

/// That the pull request of a task was closed without a merge, and nobody has decided yet what
/// becomes of the task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closing {
    /// What Nook left to a person, oldest first. None of these is tried again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<NotDropped>,
}

impl Closing {
    /// Whether a drop was refused, whatever the rule.
    pub(crate) fn was_refused(&self) -> bool {
        self.left.iter().any(|left| left.refused)
    }

    /// Whether the drop for `rule` was refused.
    fn has_refused(&self, rule: CloseRule) -> bool {
        { self.left.iter() }.any(|left| left.refused && left.rule.rule == rule)
    }

    /// Whether nothing is to be done about `verdict`, because Nook left that to a person already.
    ///
    /// What it left because of missing rights holds back no drop that is allowed now, also if the
    /// same person closed the issue again. It is only not said twice.
    fn has_left(&self, verdict: &Verdict) -> bool {
        let rule = verdict.rule();
        let is_said = || {
            matches!(verdict, Verdict::Ask(_)) && self.left.iter().any(|left| left.rule == *rule)
        };
        self.has_refused(rule.rule) || is_said()
    }

    /// The first of `verdicts` that was not left to a person. There is one at a time, so that a
    /// rule whose drop is only put off comes before the next.
    pub(crate) fn next<'a>(&self, verdicts: &'a [Result<Verdict, Error>]) -> Option<&'a Verdict> {
        let mut readable = verdicts.iter().flatten();
        readable.find(|verdict| !self.has_left(verdict))
    }
}

/// A way in which somebody on GitHub can have the task dropped, for `nook status` and the
/// terminal UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropRule {
    /// The rule.
    #[serde(flatten)]
    pub rule: CloseRule,
    /// Whether that was refused already. Nook does not try it again.
    pub refused: bool,
}

/// What a closed pull request means for the start that Nook lets a task wait for, in Waiting or in
/// Queued. It comes before all that the state says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosedInQueue {
    /// It starts only if no rule drops it before.
    Held,
    /// Its drop was refused, so it never starts, and a person has to decide.
    Refused,
}

impl Display for ClosedInQueue {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Held => "its pull request was closed, and a rule may drop the task",
            Self::Refused => {
                "its pull request was closed, and Nook could not drop the task, so you decide"
            }
        })
    }
}

/// What a rule did about a closed pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleReport {
    /// The rule.
    #[serde(flatten)]
    pub rule: AppliedRule,
    /// When, in milliseconds since the epoch.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// Why Nook did not drop the task, or `None` if it did.
    pub not_dropped: Option<String>,
}

impl RuleReport {
    /// What `recorded` says about a rule, if it does.
    pub(crate) fn of(recorded: &RecordedEvent) -> Option<Self> {
        let (rule, not_dropped) = match &recorded.event {
            Event::StateChanged(change) => (change.rule.as_deref()?, None),
            Event::NotDropped(left) => (&left.rule, Some(left.why.clone())),
            _ => return None,
        };
        Some(Self {
            rule: rule.clone(),
            at: recorded.recorded_at,
            not_dropped,
        })
    }
}

impl Display for RuleReport {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match &self.not_dropped {
            None => write!(f, "dropped by a rule: {}", self.rule),
            Some(why) => write_not_dropped(f, &self.rule, why),
        }
    }
}

impl Task {
    /// Whether its pull request was closed, nobody has decided yet what becomes of the task, and
    /// nothing runs in it. As long as that is so, Nook looks for a rule that decides. A task that
    /// waits for its start counts only if [Nook](Self::queued_by) wants that, and no person.
    #[must_use]
    pub fn waits_for_a_rule(&self) -> bool {
        self.closing.is_some() && (self.state.is_finished() || self.queued_by().is_some())
    }

    /// Whether the closed pull request keeps the task now from the start that Nook lets it wait
    /// for: nobody knows yet that no rule drops it, or that was refused. `no_rule` is as in
    /// [`Limits`](crate::hold::Limits::no_rule). It decides only this, and what is
    /// [said](Self::closed_in_queue) about the close is the same with it.
    pub(crate) fn held_by_rule(&self, no_rule: &BTreeSet<TaskId>) -> bool {
        match self.closed_in_queue() {
            Some(ClosedInQueue::Held) => !no_rule.contains(&self.id),
            Some(ClosedInQueue::Refused) => true,
            None => false,
        }
    }

    /// Whether Nook let the task wait for its start, and does not start it anymore, because its
    /// drop by a rule was refused. Only a person can go on with it.
    #[must_use]
    pub fn is_left_in_the_queue(&self) -> bool {
        self.closed_in_queue() == Some(ClosedInQueue::Refused)
    }

    /// What its closed pull request means for the start that Nook lets the task wait for, or `None`
    /// if there is no such start, if a person asked for it, or if the pull request is not closed.
    #[must_use]
    pub fn closed_in_queue(&self) -> Option<ClosedInQueue> {
        self.queued_by()?;
        Some(if self.closing.as_ref()?.was_refused() {
            ClosedInQueue::Refused
        } else {
            ClosedInQueue::Held
        })
    }

    /// The rules that Nook looks for as long as the task [waits for one](Self::waits_for_a_rule),
    /// with those that it does not try again. Otherwise there is none.
    #[must_use]
    pub fn drop_rules(&self) -> Vec<DropRule> {
        let (Some(asked), Some(closing)) = (Asked::of(self), &self.closing) else {
            return Vec::new();
        };
        let issue = asked
            .issue
            .map(|issue| CloseRule::IssueNotPlanned { issue });
        let rules = [CloseRule::Label].into_iter().chain(issue);
        let rules = rules.map(|rule| DropRule {
            rule,
            refused: closing.has_refused(rule),
        });
        rules.collect()
    }

    /// Whether that is so because of the pull request `number`.
    pub(crate) fn waits_for_a_rule_on(&self, number: u64) -> bool {
        self.is_undecided_on(number) && self.waits_for_a_rule()
    }

    /// Whether the pull request `number` was closed and nobody has decided yet what becomes of the
    /// task, also while something runs in it.
    pub(crate) fn is_undecided_on(&self, number: u64) -> bool {
        let is_it = { self.pull_request.as_ref() }.is_some_and(|known| known.number == number);
        is_it && self.closing.is_some()
    }

    /// Takes in the `status` that GitHub said, before it takes the place of the last one.
    pub(crate) fn note_closing(&mut self, status: &PullRequestStatus) {
        let was_closed = { self.pull_request_status.as_ref() }
            .is_some_and(|known| known.state == PullRequestState::Closed);
        if status.state != PullRequestState::Closed {
            self.closing = None;
        } else if !was_closed {
            self.closing = Some(Box::default());
        }
    }

    /// Ends the wait for a rule if `change` decides what becomes of the task.
    pub(crate) fn end_closing(&mut self, change: &StateChanged) {
        let does_it_again =
            change.retry.is_some() && !change.starts_conversation() && !change.is_by_nook();
        if change.to.is_closed() || does_it_again {
            self.closing = None;
        }
    }

    /// Takes in what Nook left to a person.
    pub(crate) fn note_not_dropped(&mut self, left: &NotDropped) {
        if let Some(closing) = &mut self.closing {
            closing.left.push(left.clone());
            if left.refused {
                // Nook does not try that start again.
                self.start_failed = None;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::tests::{after, changed, closed, retry};
    use super::{AppliedRule, CloseRule, NotDropped, RuleReport};
    use crate::event::{Event, StateChanged};
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    pub(crate) fn sample_label() -> AppliedRule {
        AppliedRule {
            pull_request: 40,
            rule: CloseRule::Label,
            by: Some("mika".to_owned()),
        }
    }

    pub(crate) fn sample_not_dropped() -> NotDropped {
        NotDropped {
            rule: AppliedRule {
                rule: CloseRule::IssueNotPlanned { issue: 52 },
                by: None,
                ..sample_label()
            },
            why: "GitHub does not say who closed it".to_owned(),
            refused: false,
        }
    }

    /// A task that Nook retries and that waits for a slot, and whose pull request was closed. The
    /// drop of the second one was refused.
    pub(crate) fn queued_and_closed() -> [Task; 2] {
        let failed = closed(TaskState::Failed);
        let held = changed(&failed, Trigger::AutoRetryAtLimit, Some(retry(false)));
        let refused = NotDropped {
            rule: sample_label(),
            why: "it is locked".to_owned(),
            refused: true,
        };
        let refused = after(&held, Event::NotDropped(refused));
        [held, refused]
    }

    pub(crate) fn sample_reports() -> Vec<RuleReport> {
        let NotDropped { rule, why, .. } = sample_not_dropped();
        let at = |seconds: u64| UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds);
        vec![
            RuleReport {
                rule,
                at: at(0),
                not_dropped: Some(why),
            },
            RuleReport {
                rule: sample_label(),
                at: at(60),
                not_dropped: None,
            },
        ]
    }

    pub(crate) fn all() -> Vec<Response> {
        let why = "dropped by a rule".to_owned();
        let mut dropped = StateChanged::new(TaskState::Passed, Trigger::Drop, why).unwrap();
        dropped.rule = Some(Box::new(sample_label()));
        vec![
            sample_recorded(5, Event::NotDropped(sample_not_dropped())),
            sample_recorded(6, Event::StateChanged(dropped)),
        ]
    }
}

#[cfg(test)]
mod tests;
