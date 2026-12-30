//! What may be done with a task after the user resumed it and its conversation was gone. Only the
//! events matter, so no daemon runs here.

use std::path::Path;

use nook_protocol::event::{
    CheckOutcome, CheckResult, CommitRecorded, Decider, Decision, DiffSummary, Event, Retry,
    StateChanged, Verdict,
};

use super::update::ensure_updatable;
use crate::records::status;
use crate::records::store::fixture::{created, recorded};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};
use crate::records::transition::Trigger;
use crate::run::check::event::samples::sample_result;
use crate::run::earlier::event::samples::sample_conflict;
use crate::run::fix::{self, Fault};
use crate::run::recheck::ensure_recheckable;

/// How a task ended before the user resumed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    GateFailed,
    Stopped,
    NeedsReview,
    Passed,
    Approved,
    Rejected,
    Dropped,
    RejectedAndDropped,
}

const ENDS: [End; 8] = [
    End::GateFailed,
    End::Stopped,
    End::NeedsReview,
    End::Passed,
    End::Approved,
    End::Rejected,
    End::Dropped,
    End::RejectedAndDropped,
];

/// What happens from the resume on, up to the end in which the conversation is gone.
const LOST: [&[Trigger]; 3] = [
    &[Trigger::Resume, Trigger::ConversationGone],
    &[
        Trigger::Resume,
        Trigger::PreparationSucceeded,
        Trigger::ConversationGone,
    ],
    &[
        Trigger::ResumeAtLimit,
        Trigger::SlotFreed,
        Trigger::ConversationGone,
    ],
];

/// The events of a task, and what they say.
#[derive(Clone)]
struct Told(Vec<Event>);

impl Told {
    /// `conflicts` is whether newer changes of an earlier task conflict with it.
    fn ended(end: End, conflicts: bool) -> Self {
        let conflict = sample_conflict();
        let commit = conflict.commit.clone();
        let mut told = Self(vec![
            Event::TaskCreated(created("nook/1")),
            Event::ChangesTaken(conflict.built_on.clone()),
        ]);
        told.fire(&[Trigger::PreparationSucceeded, Trigger::AgentSucceeded]);
        told.0.extend([
            Event::CommitRecorded(CommitRecorded {
                commit,
                created: true,
            }),
            Event::DiffSummaryRecorded(DiffSummary {
                base_commit: "ba5e".to_owned(),
                files: crate::run::commit::event::samples::sample_diff().files,
            }),
            Event::CheckResult(CheckResult {
                outcome: if end == End::GateFailed {
                    CheckOutcome::Failed
                } else {
                    CheckOutcome::Passed
                },
                on_fail: crate::records::config::OnFail::Fail,
                ..sample_result()
            }),
        ]);
        told.fire(match end {
            End::GateFailed => &[Trigger::CheckFailed],
            End::Stopped => &[Trigger::Interrupted],
            End::Passed => &[Trigger::ChecksPassed],
            _ => &[Trigger::SignalsFound],
        });
        match end {
            End::Approved => told.decide(Verdict::Approved { reason: None }),
            End::Rejected | End::RejectedAndDropped => told.decide(Verdict::Rejected {
                reason: "the change is wrong".to_owned(),
            }),
            _ => {}
        }
        if conflicts {
            told.0.push(Event::UpdateConflicted(Box::new(conflict)));
        }
        if matches!(end, End::Dropped | End::RejectedAndDropped) {
            told.fire(&[Trigger::Drop]);
        }
        told
    }

    fn task(&self) -> Task {
        let events = recorded(self.0.clone());
        let task = { events.iter() }.fold(None, Task::after);
        task.unwrap()
    }

    fn history(&self) -> History {
        History::read(recorded(self.0.clone()))
    }

    fn decide(&mut self, verdict: Verdict) {
        let decision = Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict,
        };
        let change = StateChanged::decided(self.task().state, decision).unwrap();
        self.0.push(Event::StateChanged(change));
    }

    /// Lets `triggers` happen one after the other. Those that start an agent say which one.
    fn fire(&mut self, triggers: &[Trigger]) {
        for &trigger in triggers {
            let reason = trigger.to_string();
            let mut change = StateChanged::new(self.task().state, trigger, reason).unwrap();
            change.retry = change.starts_run().then(|| Retry {
                prompt: None,
                agent: "fake".to_owned(),
                interactive: trigger == Trigger::Talk,
                fix: Vec::new(),
            });
            self.0.push(Event::StateChanged(change));
        }
    }

    /// The user talks to the agent, and nothing happens.
    fn talk_in_vain(&mut self) {
        self.fire(&[Trigger::Talk]);
        let stop = self.history().if_untouched().unwrap();
        self.0
            .push(Event::StateChanged(StateChanged::back_to(stop)));
    }

    fn answers(&self) -> Answers {
        let (task, history) = (self.task(), self.history());
        let details = status::describe(task.clone(), Path::new("/no/logs"), self.history());
        let plan = fix::plan(&details, 0, 0);
        Answers {
            can_be_rechecked: ensure_recheckable(&task, &history).is_ok(),
            can_be_updated: ensure_updatable(&task, &history).is_ok(),
            can_be_fixed: task.can_be_fixed(),
            faults: plan.map_or_default(|plan| plan.faults()),
            rejection: task.rejection().map(str::to_owned),
        }
    }
}

/// What the task answers to those who want to do something with it.
#[derive(Debug, PartialEq, Eq)]
struct Answers {
    can_be_rechecked: bool,
    can_be_updated: bool,
    can_be_fixed: bool,
    faults: Vec<Fault>,
    rejection: Option<String>,
}

#[test]
fn a_task_whose_conversation_is_gone_allows_what_it_allowed_before_the_resume() {
    for end in ENDS {
        for conflicts in [false, true] {
            let before = Told::ended(end, conflicts);
            let answers = before.answers();
            for lost in LOST {
                let mut told = before.clone();
                told.fire(lost);
                assert_eq!(told.task().state, TaskState::Failed);
                assert_eq!(told.answers(), answers, "{end:?}, {conflicts}, {lost:?}");

                // Resumed in vain once more.
                let mut again = told.clone();
                again.fire(lost);
                assert_eq!(again.answers(), answers, "{end:?}, {conflicts}, twice");

                told.talk_in_vain();
                assert_eq!(told.task().state, TaskState::Failed);
                assert_eq!(told.answers(), answers, "{end:?}, {conflicts}, talked");
            }
        }
    }
}

/// The test above compares, and this one says what is compared.
#[test]
fn a_rejection_and_a_verdict_are_not_forgotten_with_the_conversation() {
    let lost = |end| {
        let mut told = Told::ended(end, false);
        told.fire(LOST[1]);
        told
    };
    let refused = |end| {
        let told = lost(end);
        let refused = ensure_recheckable(&told.task(), &told.history());
        refused.map_err(|error| error.to_string())
    };
    let rejected = "task 1 was rejected by the user, so it is not rechecked";
    assert_eq!(refused(End::Rejected), Err(rejected.to_owned()));
    let passed = "task 1 is failed, and was passed before its conversation could not go on; only \
                  a task that needs review, failed, or ended in an error can be rechecked";
    assert_eq!(refused(End::Passed), Err(passed.to_owned()));
    assert_eq!(refused(End::Approved), Err(passed.to_owned()));
    assert_eq!(refused(End::NeedsReview), Ok(()));
    assert_eq!(refused(End::GateFailed), Ok(()));

    let answers = lost(End::Rejected).answers();
    assert_eq!(answers.rejection.as_deref(), Some("the change is wrong"));
    assert!(!answers.can_be_updated && !answers.can_be_fixed);
    let faults = lost(End::GateFailed).answers().faults;
    assert!(
        matches!(faults[..], [Fault::GateNotPassed { .. }]),
        "{faults:?}"
    );

    // An approval was for a Passed task. It does not come back with one that is Failed.
    let stopped = lost(End::Approved).history().stopped.unwrap();
    assert_eq!(stopped.change.decision, None);
}

#[test]
fn a_run_that_ends_in_another_way_says_itself_what_may_be_done() {
    let rejected = Told::ended(End::Rejected, false);
    for (triggers, state) in [
        (
            [
                Trigger::PreparationSucceeded,
                Trigger::AgentSucceeded,
                Trigger::CheckFailed,
            ],
            TaskState::Failed,
        ),
        (
            [
                Trigger::PreparationSucceeded,
                Trigger::AgentSucceeded,
                Trigger::SignalsFound,
            ],
            TaskState::NeedsReview,
        ),
    ] {
        // Also if the conversation was gone in an earlier run.
        for start in [
            &[Trigger::Resume][..],
            &[Trigger::Resume, Trigger::ConversationGone, Trigger::Retry],
        ] {
            let mut told = rejected.clone();
            told.fire(start);
            told.fire(&triggers);
            let task = told.task();
            assert_eq!(task.verdict_state(), state);
            assert_eq!(task.rejection(), None);
            assert_eq!(task.before_resume, None);
        }
    }
}
