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
use crate::hold::Hold;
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

    /// What keeps the task from the start that Nook lets it wait for: a rule may still drop it, or
    /// that was refused. `no_rule` is as in [`Limits`](crate::hold::Limits::no_rule).
    pub(crate) fn held_by_rule(&self, no_rule: &BTreeSet<TaskId>) -> Option<Hold> {
        let closing = self.closing.as_ref().filter(|_| self.waits_for_a_rule())?;
        let is_refused = closing.was_refused();
        (is_refused || !no_rule.contains(&self.id))
            .then_some(Hold::ClosedPullRequest { is_refused })
    }

    /// Whether Nook let the task wait for its start, and does not start it anymore, because its
    /// drop by a rule was refused. Only a person can go on with it.
    #[must_use]
    pub fn is_left_in_the_queue(&self) -> bool {
        let was_refused = self.closing.as_ref().is_some_and(|it| it.was_refused());
        was_refused && self.queued_by().is_some()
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
mod tests {
    use std::collections::BTreeSet;
    use std::time::UNIX_EPOCH;

    use super::samples::{queued_and_closed, sample_label, sample_not_dropped};
    use super::{CloseRule, Closing, NotDropped, PullRequestState, PullRequestStatus};
    use crate::event::{Event, PullRequest, RecordedEvent, Retry, StateChanged};
    use crate::hold::Hold;
    use crate::issue::Issue;
    use crate::protocol::samples::issue::sample_issue;
    use crate::pull_request::event::samples::{sample_pull_request, sample_status};
    use crate::pull_request::repository_with;
    use crate::task::samples::task;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    pub(super) fn after(task: &Task, event: Event) -> Task {
        let recorded = RecordedEvent {
            seq: 9,
            task: task.id,
            recorded_at: UNIX_EPOCH,
            event,
        };
        Task::after(Some(task.clone()), &recorded).unwrap()
    }

    fn told(task: &Task, state: PullRequestState) -> Task {
        let status = PullRequestStatus {
            state,
            ..sample_status()
        };
        after(task, Event::PullRequestObserved(Box::new(status)))
    }

    /// A task in `state` whose pull request was closed.
    pub(super) fn closed(state: TaskState) -> Task {
        let open = Event::PullRequestRecorded(sample_pull_request());
        told(&after(&task(state), open), PullRequestState::Closed)
    }

    pub(super) fn retry(interactive: bool) -> Retry {
        Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive,
            fix: Vec::new(),
        }
    }

    pub(super) fn changed(task: &Task, trigger: Trigger, retry: Option<Retry>) -> Task {
        let mut change = StateChanged::new(task.state, trigger, "why".to_owned()).unwrap();
        change.retry = retry;
        after(task, Event::StateChanged(change))
    }

    #[test]
    fn a_task_waits_for_a_rule_from_the_close_until_the_pull_request_is_open_again() {
        let recorded = Event::PullRequestRecorded(sample_pull_request());
        let open = told(
            &after(&task(TaskState::Passed), recorded),
            PullRequestState::Open,
        );
        assert!(!open.waits_for_a_rule());

        let closed = told(&open, PullRequestState::Closed);
        assert!(closed.waits_for_a_rule());
        assert!(closed.waits_for_a_rule_on(40));
        assert!(!closed.waits_for_a_rule_on(41));

        for state in [PullRequestState::Open, PullRequestState::Merged] {
            assert!(!told(&closed, state).waits_for_a_rule(), "{state:?}");
        }
    }

    #[test]
    fn another_pull_request_ends_the_wait_and_a_later_close_begins_a_new_one() {
        let left = after(
            &closed(TaskState::Passed),
            Event::NotDropped(sample_not_dropped()),
        );
        let another = PullRequest {
            number: 41,
            ..sample_pull_request()
        };
        let another = after(&left, Event::PullRequestRecorded(another));
        assert_eq!(another.closing, None);

        let closed = told(&another, PullRequestState::Closed);
        assert_eq!(closed.closing.as_deref(), Some(&Closing::default()));
    }

    #[test]
    fn what_was_left_to_a_person_stays_when_github_says_something_new() {
        let left = after(
            &closed(TaskState::Passed),
            Event::NotDropped(sample_not_dropped()),
        );
        let told = told(&left, PullRequestState::Closed);
        let expected = Closing {
            left: vec![sample_not_dropped()],
        };
        assert_eq!(told.closing.as_deref(), Some(&expected));
    }

    /// An issue in the repository of the sample pull request, or in the one with this name.
    fn from_issue(task: &Task, repository: &str) -> Task {
        let issue = Issue {
            number: 52,
            url: format!("https://github.com/{repository}/issues/52"),
            ..sample_issue()
        };
        Task {
            issue: Some(issue),
            ..task.clone()
        }
    }

    #[test]
    fn a_task_names_the_rules_that_can_drop_it_and_those_that_were_refused() {
        let rules = |task: &Task| {
            let rules = task.drop_rules().into_iter();
            rules
                .map(|known| (known.rule, known.refused))
                .collect::<Vec<_>>()
        };
        let not_planned = CloseRule::IssueNotPlanned { issue: 52 };
        let repository = repository_with(&sample_pull_request()).unwrap();
        let closed = closed(TaskState::Passed);
        let open = told(&closed, PullRequestState::Open);
        assert_eq!(rules(&from_issue(&open, &repository)), []);
        let elsewhere = from_issue(&closed, "yournook/elsewhere");
        assert_eq!(rules(&elsewhere), [(CloseRule::Label, false)]);

        let task = from_issue(&closed, &repository);
        // Another person can still close the issue.
        let unclear = after(&task, Event::NotDropped(sample_not_dropped()));
        let both = [(CloseRule::Label, false), (not_planned, false)];
        assert_eq!(rules(&unclear), both);
        let refused = NotDropped {
            refused: true,
            ..sample_not_dropped()
        };
        let refused = after(&unclear, Event::NotDropped(refused));
        let one = [(CloseRule::Label, false), (not_planned, true)];
        assert_eq!(rules(&refused), one);
        assert_eq!(rules(&told(&refused, PullRequestState::Closed)), one);
    }

    #[test]
    fn only_a_person_who_has_it_done_again_or_closes_it_ends_the_wait() {
        let passed = closed(TaskState::Passed);
        for trigger in [Trigger::Fix, Trigger::FixAtLimit] {
            let again = changed(&passed, trigger, Some(retry(false)));
            assert_eq!(again.closing, None, "{trigger:?}");
            // The label can still be there when that run ends.
            let told = told(&again, PullRequestState::Closed);
            assert_eq!(told.closing, None, "{trigger:?}");
        }
        assert_eq!(changed(&passed, Trigger::Drop, None).closing, None);

        let failed = closed(TaskState::Failed);
        let by_nook = changed(&failed, Trigger::AutoRetry, Some(retry(false)));
        assert!(by_nook.closing.is_some());
        // Nothing decides about a task in which something runs.
        assert!(!by_nook.waits_for_a_rule());

        // Nobody decided anything when a limit is over either. A task that waits for a slot then can
        // still be dropped.
        let stopped = closed(TaskState::Error);
        for (trigger, waits) in [
            (Trigger::ConditionMet, false),
            (Trigger::ConditionMetAtLimit, true),
        ] {
            let resumed = changed(&stopped, trigger, Some(retry(false)));
            assert!(resumed.closing.is_some(), "{trigger:?}");
            assert_eq!(resumed.waits_for_a_rule(), waits, "{trigger:?}");
        }
        let queued = changed(&failed, Trigger::AutoRetryAtLimit, Some(retry(false)));
        assert!(queued.waits_for_a_rule());
        assert!(!told(&queued, PullRequestState::Open).waits_for_a_rule());
        let by_a_person = changed(&failed, Trigger::RetryAtLimit, Some(retry(false)));
        assert!(!by_a_person.waits_for_a_rule());
        let resumed = changed(&stopped, Trigger::Resume, Some(retry(false)));
        assert_eq!(resumed.closing, None, "a person resumed it");
    }

    #[test]
    fn a_queued_task_is_held_until_no_rule_asks_for_its_drop_and_for_good_after_a_refusal() {
        let [held, refused] = queued_and_closed();
        let why = |is_refused| Some(Hold::ClosedPullRequest { is_refused });
        let (unknown, cleared) = (BTreeSet::new(), BTreeSet::from([held.id]));
        assert_eq!(held.held_by_rule(&unknown), why(false));
        assert_eq!(held.held_by_rule(&cleared), None);
        assert_eq!(refused.held_by_rule(&unknown), why(true));
        assert_eq!(refused.held_by_rule(&cleared), why(true));
        assert!(!held.is_left_in_the_queue() && refused.is_left_in_the_queue());
        assert!(!held.needs_person() && refused.needs_person());

        // Neither a person who queued it nor an open pull request leaves anything to a rule.
        let failed = closed(TaskState::Failed);
        let by_a_person = changed(&failed, Trigger::RetryAtLimit, Some(retry(false)));
        assert_eq!(by_a_person.held_by_rule(&unknown), None);
        // Also if it was closed only after they had decided.
        let open = told(&by_a_person, PullRequestState::Open);
        let closed_later = told(&open, PullRequestState::Closed);
        assert!(closed_later.closing.is_some() && !closed_later.waits_for_a_rule());
        assert_eq!(closed_later.held_by_rule(&unknown), None);
        let open = told(&refused, PullRequestState::Open);
        assert_eq!(open.held_by_rule(&unknown), None);
        assert!(!open.is_left_in_the_queue());
        // A stopped task can be refused too, and nothing of it is in the queue.
        let left = NotDropped {
            refused: true,
            ..sample_not_dropped()
        };
        let stopped = after(&failed, Event::NotDropped(left));
        assert!(!stopped.is_left_in_the_queue());
    }

    #[test]
    fn a_task_names_the_rule_only_while_it_is_dropped_by_it() {
        let mut change =
            StateChanged::new(TaskState::Passed, Trigger::Drop, "why".to_owned()).unwrap();
        change.rule = Some(Box::new(sample_label()));
        let dropped = after(&closed(TaskState::Passed), Event::StateChanged(change));
        assert_eq!(dropped.dropped_by.as_deref(), Some(&sample_label()));
        let again = changed(&dropped, Trigger::Retry, Some(retry(false)));
        assert_eq!(again.dropped_by, None);
    }

    #[test]
    fn a_conversation_and_a_recheck_decide_nothing() {
        let passed = closed(TaskState::Passed);
        let talks = changed(&passed, Trigger::Talk, Some(retry(true)));
        assert!(talks.closing.is_some());
        assert!(!talks.waits_for_a_rule());
        assert!(!talks.waits_for_a_rule_on(40));
        // What is known about it can still be recorded, until somebody decides.
        assert!(talks.is_undecided_on(40));
        assert!(!talks.is_undecided_on(41));
        assert!(!told(&talks, PullRequestState::Open).is_undecided_on(40));

        let checked = changed(&closed(TaskState::Failed), Trigger::Recheck, None);
        assert!(checked.closing.is_some());
    }

    #[test]
    fn a_task_whose_pull_request_is_open_has_nothing_to_leave() {
        let open = after(
            &task(TaskState::Passed),
            Event::PullRequestRecorded(sample_pull_request()),
        );
        let after = after(&open, Event::NotDropped(sample_not_dropped()));
        assert_eq!(after.closing, None);
    }

    #[test]
    fn a_rule_names_what_was_done_and_by_whom() {
        assert_eq!(
            sample_label().to_string(),
            "PR #40 was closed, and it has the label \"nook: wontfix\" from mika"
        );
        let mut issue = sample_not_dropped().rule;
        assert_eq!(
            issue.to_string(),
            "PR #40 was closed, and issue #52 was closed as not planned"
        );
        issue.by = Some("noor".to_owned());
        assert_eq!(
            issue.to_string(),
            "PR #40 was closed, and issue #52 was closed as not planned by noor"
        );
    }
}
