//! The task state machine: which triggers move a task to which state.
//!
//! [`next`] holds the whole transition table. Everything else that starts a
//! task or changes its state goes through it, so that [`TaskCreated`] and
//! [`StateChanged`] values built here never describe a transition the table
//! does not allow. The event store does not judge transitions itself.

mod error;

use std::fmt;
use std::path::PathBuf;

pub use error::TransitionError;

use crate::Error;
use crate::event::{Decision, Retry, StateChanged, TaskCreated, Verdict};
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::pattern::PathPattern;
use crate::task::{TaskState, TaskTitle};

/// Something that happened to a task and may move it to another state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// `nook run` with a free slot.
    Run,
    /// `nook run` at the concurrency limit.
    RunAtLimit,
    /// A slot became free for a queued task.
    SlotFreed,
    /// The user cancelled a queued task.
    Cancel,
    /// The worktree was created and setup succeeded.
    PreparationSucceeded,
    /// Creating the worktree or running setup failed.
    PreparationFailed,
    /// The agent exited with code 0.
    AgentSucceeded,
    /// The agent could not be started, exited with a non-zero code, or was
    /// killed by a signal.
    AgentFailed,
    /// The agent ran longer than its timeout.
    AgentTimedOut,
    /// The user interrupted the task while it was active.
    Interrupted,
    /// A shared Git setting changed while the agent or the checks ran, or a ref
    /// became an alias of the task branch.
    SettingsChanged,
    /// Committing the agent's changes failed.
    CommitFailed,
    /// Every check passed and no signal was found.
    ChecksPassed,
    /// No check failed, but at least one signal was found.
    SignalsFound,
    /// A check failed or timed out.
    CheckFailed,
    /// A check could not be started, or it ended without a usable result.
    CheckNotStarted,
    /// The user approved a task that needs review.
    Approve,
    /// The user sent back a task that needs review.
    Reject,
    /// The user removed the worktree of a finished task.
    Clean,
    /// The user gave up a task that is queued or has ended.
    Drop,
    /// The pull request of a task that has ended was merged on GitHub. After an error, the
    /// user decides, because the worktree can hold what was never checked.
    Merge,
    /// The daemon stopped while the task was active, and the next daemon
    /// found it so on startup.
    DaemonCrashed,
    /// The user asked for the checks of a task that has ended to run again, with
    /// a free slot.
    Recheck,
    /// The user asked for the agent of a task that has ended to run again, with a
    /// free slot.
    Retry,
    /// The user asked for the agent of a task that has ended to run again, at the
    /// concurrency limit.
    RetryAtLimit,
    /// The user started a conversation with the agent of a task that has ended,
    /// with or without a free slot.
    Talk,
    /// A conversation that was started on a Passed task ended and changed nothing.
    /// The caller knows where it was started; the table does not.
    NothingChanged,
    /// The user let the agent fix what is wrong with a task or its pull request, with a
    /// free slot.
    Fix,
    /// The same at the concurrency limit.
    FixAtLimit,
    /// The agent that was to fix a Failed task ended well and changed nothing. The caller
    /// knows where it was started; the table does not.
    NothingFixed,
}

impl Trigger {
    pub(crate) const ALL: [Self; 30] = [
        Self::Run,
        Self::RunAtLimit,
        Self::SlotFreed,
        Self::Cancel,
        Self::PreparationSucceeded,
        Self::PreparationFailed,
        Self::AgentSucceeded,
        Self::AgentFailed,
        Self::AgentTimedOut,
        Self::Interrupted,
        Self::SettingsChanged,
        Self::CommitFailed,
        Self::ChecksPassed,
        Self::SignalsFound,
        Self::CheckFailed,
        Self::CheckNotStarted,
        Self::Approve,
        Self::Reject,
        Self::Clean,
        Self::Drop,
        Self::Merge,
        Self::DaemonCrashed,
        Self::Recheck,
        Self::Retry,
        Self::RetryAtLimit,
        Self::Talk,
        Self::NothingChanged,
        Self::Fix,
        Self::FixAtLimit,
        Self::NothingFixed,
    ];

    /// The name of the trigger, as shown in errors.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::RunAtLimit => "run_at_limit",
            Self::SlotFreed => "slot_freed",
            Self::Cancel => "cancel",
            Self::PreparationSucceeded => "preparation_succeeded",
            Self::PreparationFailed => "preparation_failed",
            Self::AgentSucceeded => "agent_succeeded",
            Self::AgentFailed => "agent_failed",
            Self::AgentTimedOut => "agent_timed_out",
            Self::Interrupted => "interrupted",
            Self::SettingsChanged => "settings_changed",
            Self::CommitFailed => "commit_failed",
            Self::ChecksPassed => "checks_passed",
            Self::SignalsFound => "signals_found",
            Self::CheckFailed => "check_failed",
            Self::CheckNotStarted => "check_not_started",
            Self::Approve => "approve",
            Self::Reject => "reject",
            Self::Clean => "clean",
            Self::Drop => "drop",
            Self::Merge => "merge",
            Self::DaemonCrashed => "daemon_crashed",
            Self::Recheck => "recheck",
            Self::Retry => "retry",
            Self::RetryAtLimit => "retry_at_limit",
            Self::Talk => "talk",
            Self::NothingChanged => "nothing_changed",
            Self::Fix => "fix",
            Self::FixAtLimit => "fix_at_limit",
            Self::NothingFixed => "nothing_fixed",
        }
    }
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The state that `trigger` moves a task in `from` to, where `None` is a task
/// not yet created.
///
/// Both matches name every case, so a new state or trigger does not compile
/// until it has a place in the table.
fn next(from: Option<TaskState>, trigger: Trigger) -> Result<TaskState, Error> {
    use TaskState::{
        Cleaned, Dropped, Error, Failed, Merged, NeedsReview, Passed, Preparing, Queued, Running,
        Verifying,
    };
    use Trigger::{
        AgentFailed, AgentSucceeded, AgentTimedOut, Approve, Cancel, CheckFailed, CheckNotStarted,
        ChecksPassed, Clean, CommitFailed, DaemonCrashed, Drop, Fix, FixAtLimit, Interrupted,
        Merge, NothingChanged, NothingFixed, PreparationFailed, PreparationSucceeded, Recheck,
        Reject, Retry, RetryAtLimit, Run, RunAtLimit, SettingsChanged, SignalsFound, SlotFreed,
        Talk,
    };

    let accepted = match from {
        None => matches!(trigger, Run | RunAtLimit),
        Some(Queued) => matches!(trigger, SlotFreed | Cancel | Drop),
        Some(Preparing) => matches!(
            trigger,
            PreparationSucceeded | PreparationFailed | Interrupted | DaemonCrashed
        ),
        Some(Running) => matches!(
            trigger,
            AgentSucceeded
                | AgentFailed
                | AgentTimedOut
                | Interrupted
                | DaemonCrashed
                | NothingChanged
                | NothingFixed
        ),
        Some(Verifying) => matches!(
            trigger,
            SettingsChanged
                | CommitFailed
                | ChecksPassed
                | SignalsFound
                | CheckFailed
                | CheckNotStarted
                | Interrupted
                | DaemonCrashed
        ),
        Some(NeedsReview) => matches!(
            trigger,
            Approve | Reject | Clean | Drop | Merge | Recheck | Talk
        ),
        Some(Passed) => matches!(trigger, Clean | Drop | Merge | Talk | Fix | FixAtLimit),
        Some(Failed) => matches!(
            trigger,
            Clean | Drop | Merge | Recheck | Retry | RetryAtLimit | Talk | Fix | FixAtLimit
        ),
        Some(Error) => matches!(
            trigger,
            Clean | Drop | Recheck | Retry | RetryAtLimit | Talk
        ),
        Some(Cleaned | Merged) => false,
        Some(Dropped) => matches!(trigger, Retry | RetryAtLimit),
    };
    if !accepted {
        return Err(TransitionError::InvalidTransition { from, trigger }.into());
    }
    Ok(match trigger {
        Run | Retry | Fix | SlotFreed => Preparing,
        RunAtLimit | RetryAtLimit | FixAtLimit => Queued,
        PreparationSucceeded | Talk => Running,
        AgentSucceeded | Recheck => Verifying,
        ChecksPassed | Approve | NothingChanged => Passed,
        SignalsFound => NeedsReview,
        CheckFailed | Reject | NothingFixed => Failed,
        PreparationFailed | AgentFailed | AgentTimedOut | Interrupted | SettingsChanged
        | CommitFailed | CheckNotStarted | DaemonCrashed => Error,
        Cancel | Clean => Cleaned,
        Drop => Dropped,
        Merge => Merged,
    })
}

/// Every row of the transition table: the state a task is in, where `None` is a
/// task not yet created, the trigger, and the state it moves the task to.
pub fn transitions() -> impl Iterator<Item = (Option<TaskState>, Trigger, TaskState)> {
    let origins = std::iter::once(None).chain(TaskState::ALL.into_iter().map(Some));
    origins.flat_map(|from| {
        Trigger::ALL
            .into_iter()
            .filter_map(move |trigger| Some((from, trigger, next(from, trigger).ok()?)))
    })
}

/// Checks that `reason` says something, for the error of a transition.
fn require_reason(
    from: Option<TaskState>,
    trigger: Trigger,
    reason: String,
) -> Result<String, Error> {
    if reason.trim().is_empty() {
        return Err(TransitionError::MissingReason { from, trigger }.into());
    }
    Ok(reason)
}

impl TaskCreated {
    /// A new task that starts in the state `trigger` gives a new task.
    ///
    /// # Errors
    ///
    /// Returns [`TransitionError::InvalidTransition`] if `trigger` does not start a
    /// task and [`TransitionError::MissingReason`] if `reason` is blank.
    pub fn new(
        trigger: Trigger,
        branch: String,
        worktree: PathBuf,
        reason: String,
    ) -> Result<Self, Error> {
        let state = next(None, trigger)?;
        Ok(Self {
            branch,
            worktree,
            state,
            reason: require_reason(None, trigger, reason)?,
            prompt: None,
            agent: None,
            scope: Vec::new(),
            interactive: false,
            issue: None,
            title: None,
        })
    }

    /// This task with `agent` as the name of the agent that runs it.
    #[must_use]
    pub fn with_agent(self, agent: String) -> Self {
        Self {
            agent: Some(agent),
            ..self
        }
    }

    /// This task with `prompt` as what the user wrote.
    #[must_use]
    pub fn with_prompt(self, prompt: String) -> Self {
        Self {
            prompt: Some(prompt),
            ..self
        }
    }

    /// This task with `issue` as the one that the user started it from, if there is one.
    #[must_use]
    pub fn with_issue(self, issue: Option<Issue>) -> Self {
        Self { issue, ..self }
    }

    /// This task with `title` as the one that the user gave it, if they did.
    #[must_use]
    pub fn with_title(self, title: Option<TaskTitle>) -> Self {
        Self { title, ..self }
    }

    /// This task with `scope` as the files that the user expects it to change.
    #[must_use]
    pub fn with_scope(self, scope: Vec<PathPattern>) -> Self {
        Self { scope, ..self }
    }

    /// This task with an agent that the user talks to on a terminal.
    #[must_use]
    pub fn interactive(self) -> Self {
        Self {
            interactive: true,
            ..self
        }
    }
}

impl StateChanged {
    /// The change that `trigger` makes to a task in `from`.
    ///
    /// # Errors
    ///
    /// Returns [`TransitionError::InvalidTransition`] if the table has no row for
    /// `from` and `trigger`, and [`TransitionError::MissingReason`] if `reason` is
    /// blank.
    pub fn new(from: TaskState, trigger: Trigger, reason: String) -> Result<Self, Error> {
        let to = next(Some(from), trigger)?;
        Ok(Self {
            from,
            to,
            reason: require_reason(Some(from), trigger, reason)?,
            decision: None,
            retry: None,
            interrupted: trigger == Trigger::Interrupted,
            back_from: None,
            more_time: Vec::new(),
        })
    }

    /// The change that brings a task back to where `stop` had put it, after a
    /// conversation in which nothing happened. It has the reason and the decision of
    /// `stop`, so that a task that a person rejected stays rejected.
    pub(crate) fn back_to(stop: Self) -> Self {
        Self {
            back_from: Some(stop.previous_state()),
            from: TaskState::Running,
            to: stop.to,
            reason: stop.reason,
            decision: stop.decision,
            retry: None,
            interrupted: false,
            more_time: Vec::new(),
        }
    }

    /// This change with `more_time` as the new limits of the gates that did not finish.
    #[must_use]
    pub fn with_more_time(self, more_time: Vec<GateLimit>) -> Self {
        Self { more_time, ..self }
    }

    /// This change with `retry` as what the agent runs with again.
    #[must_use]
    pub fn with_retry(self, retry: Retry) -> Self {
        Self {
            retry: Some(retry),
            ..self
        }
    }

    /// The change that the `decision` of a person makes to a task in `from`.
    ///
    /// The reason of the change is the one the person gave, or says that the
    /// user approved if an approval has none.
    ///
    /// # Errors
    ///
    /// Returns [`TransitionError::InvalidTransition`] if the table has no row for
    /// `from` and the decision, and [`TransitionError::MissingReason`] if the reason is
    /// blank.
    pub fn decided(from: TaskState, decision: Decision) -> Result<Self, Error> {
        let (trigger, reason) = match &decision.verdict {
            Verdict::Approved { reason } => (
                Trigger::Approve,
                reason
                    .clone()
                    .unwrap_or_else(|| "approved by the user".to_owned()),
            ),
            Verdict::Rejected { reason } => (Trigger::Reject, reason.clone()),
        };
        Ok(Self {
            decision: Some(decision),
            ..Self::new(from, trigger, reason)?
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;

    use nook_test_support::TempHome;
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::{TransitionError, Trigger};
    use crate::Error;
    use crate::event::{Decider, Decision, Event, StateChanged, TaskCreated, Verdict};
    use crate::paths::NookDir;
    use crate::store::EventStore;
    use crate::task::TaskState::{
        self, Cleaned, Dropped, Error as Errored, Failed, Merged, NeedsReview, Passed, Preparing,
        Queued, Running, Verifying,
    };

    /// The transition table of issue #8, row by row, with the crash recovery
    /// rows of issue #12, the changed settings of issue #34, and the interruption of
    /// every active state of issue #24, Needs review of issue #69, the recheck of
    /// issue #79, the retry of issue #80, the drop of issue #104, the conversation of
    /// issue #108, the merge of issue #111, and the fix of issue #145.
    const TABLE: [(Option<TaskState>, Trigger, TaskState); 54] = [
        (None, Trigger::Run, Preparing),
        (None, Trigger::RunAtLimit, Queued),
        (Some(Queued), Trigger::SlotFreed, Preparing),
        (Some(Queued), Trigger::Cancel, Cleaned),
        (Some(Preparing), Trigger::PreparationSucceeded, Running),
        (Some(Preparing), Trigger::PreparationFailed, Errored),
        (Some(Running), Trigger::AgentSucceeded, Verifying),
        (Some(Running), Trigger::AgentFailed, Errored),
        (Some(Running), Trigger::AgentTimedOut, Errored),
        (Some(Running), Trigger::Interrupted, Errored),
        (Some(Verifying), Trigger::SettingsChanged, Errored),
        (Some(Verifying), Trigger::CommitFailed, Errored),
        (Some(Verifying), Trigger::ChecksPassed, Passed),
        (Some(Verifying), Trigger::CheckFailed, Failed),
        (Some(Verifying), Trigger::CheckNotStarted, Errored),
        (Some(Passed), Trigger::Clean, Cleaned),
        (Some(Failed), Trigger::Clean, Cleaned),
        (Some(Errored), Trigger::Clean, Cleaned),
        (Some(Preparing), Trigger::DaemonCrashed, Errored),
        (Some(Running), Trigger::DaemonCrashed, Errored),
        (Some(Verifying), Trigger::DaemonCrashed, Errored),
        (Some(Preparing), Trigger::Interrupted, Errored),
        (Some(Verifying), Trigger::Interrupted, Errored),
        (Some(Verifying), Trigger::SignalsFound, NeedsReview),
        (Some(NeedsReview), Trigger::Approve, Passed),
        (Some(NeedsReview), Trigger::Reject, Failed),
        (Some(NeedsReview), Trigger::Clean, Cleaned),
        (Some(NeedsReview), Trigger::Recheck, Verifying),
        (Some(Failed), Trigger::Recheck, Verifying),
        (Some(Errored), Trigger::Recheck, Verifying),
        (Some(Failed), Trigger::Retry, Preparing),
        (Some(Errored), Trigger::Retry, Preparing),
        (Some(Failed), Trigger::RetryAtLimit, Queued),
        (Some(Errored), Trigger::RetryAtLimit, Queued),
        (Some(NeedsReview), Trigger::Talk, Running),
        (Some(Passed), Trigger::Talk, Running),
        (Some(Failed), Trigger::Talk, Running),
        (Some(Errored), Trigger::Talk, Running),
        (Some(Running), Trigger::NothingChanged, Passed),
        (Some(Queued), Trigger::Drop, Dropped),
        (Some(NeedsReview), Trigger::Drop, Dropped),
        (Some(Passed), Trigger::Drop, Dropped),
        (Some(Failed), Trigger::Drop, Dropped),
        (Some(Errored), Trigger::Drop, Dropped),
        (Some(Dropped), Trigger::Retry, Preparing),
        (Some(Dropped), Trigger::RetryAtLimit, Queued),
        (Some(NeedsReview), Trigger::Merge, Merged),
        (Some(Passed), Trigger::Merge, Merged),
        (Some(Failed), Trigger::Merge, Merged),
        (Some(Passed), Trigger::Fix, Preparing),
        (Some(Passed), Trigger::FixAtLimit, Queued),
        (Some(Failed), Trigger::Fix, Preparing),
        (Some(Failed), Trigger::FixAtLimit, Queued),
        (Some(Running), Trigger::NothingFixed, Failed),
    ];

    fn table_row(from: Option<TaskState>, trigger: Trigger) -> Option<TaskState> {
        TABLE
            .iter()
            .find(|row| row.0 == from && row.1 == trigger)
            .map(|row| row.2)
    }

    /// Applies `trigger` through the public constructors.
    fn apply(from: Option<TaskState>, trigger: Trigger) -> Result<TaskState, Error> {
        let reason = "because".to_owned();
        match from {
            None => TaskCreated::new(trigger, "b".to_owned(), PathBuf::from("/w"), reason)
                .map(|created| created.state),
            Some(from) => StateChanged::new(from, trigger, reason).map(|change| change.to),
        }
    }

    fn origins() -> impl Iterator<Item = Option<TaskState>> {
        std::iter::once(None).chain(TaskState::ALL.into_iter().map(Some))
    }

    #[test]
    fn every_row_of_the_table_is_accepted() {
        for (from, trigger, to) in TABLE {
            assert_eq!(apply(from, trigger).unwrap(), to, "{from:?} on {trigger}");
        }
    }

    #[test]
    fn every_pair_outside_the_table_is_rejected_naming_state_and_trigger() {
        let mut rejected = 0;
        for from in origins() {
            for trigger in Trigger::ALL {
                if table_row(from, trigger).is_some() {
                    continue;
                }
                rejected += 1;
                let error = apply(from, trigger).unwrap_err();
                assert!(
                    matches!(error, Error::Transition(TransitionError::InvalidTransition { from: f, trigger: t }) if f == from && t == trigger),
                    "{from:?} on {trigger}: {error:?}"
                );
                let message = error.to_string();
                let state = from.map_or("new", TaskState::as_str);
                assert!(message.contains(state), "{message}");
                assert!(message.contains(trigger.as_str()), "{message}");
            }
        }
        assert_eq!(
            rejected,
            origins().count() * Trigger::ALL.len() - TABLE.len()
        );
    }

    #[test]
    fn a_task_starts_only_in_queued_or_preparing() {
        let starts: HashSet<TaskState> = Trigger::ALL
            .into_iter()
            .filter_map(|trigger| apply(None, trigger).ok())
            .collect();
        for state in TaskState::ALL {
            assert_eq!(
                starts.contains(&state),
                matches!(state, Queued | Preparing),
                "{state} as an initial state"
            );
        }
    }

    #[test]
    fn no_state_moves_to_itself() {
        for state in TaskState::ALL {
            for trigger in Trigger::ALL {
                if let Ok(to) = apply(Some(state), trigger) {
                    assert_ne!(to, state, "{state} on {trigger}");
                }
            }
        }
    }

    #[test]
    fn a_blank_reason_is_rejected() {
        for reason in ["", "  \n"] {
            let error =
                StateChanged::new(Running, Trigger::AgentSucceeded, reason.to_owned()).unwrap_err();
            assert!(matches!(
                error,
                Error::Transition(TransitionError::MissingReason {
                    from: Some(Running),
                    trigger: Trigger::AgentSucceeded
                })
            ));
            let error = TaskCreated::new(
                Trigger::Run,
                "b".to_owned(),
                PathBuf::from("/w"),
                reason.to_owned(),
            )
            .unwrap_err();
            assert!(matches!(
                error,
                Error::Transition(TransitionError::MissingReason {
                    from: None,
                    trigger: Trigger::Run
                })
            ));
        }
    }

    fn decision(verdict: Verdict) -> Decision {
        Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict,
        }
    }

    #[test]
    fn a_decision_moves_a_task_that_needs_review_and_is_recorded_with_it() {
        let approved = Verdict::Approved { reason: None };
        let change = StateChanged::decided(NeedsReview, decision(approved.clone())).unwrap();
        assert_eq!((change.from, change.to), (NeedsReview, Passed));
        assert_eq!(change.reason, "approved by the user");
        assert_eq!(change.decision, Some(decision(approved)));

        let approved = Verdict::Approved {
            reason: Some("fine".to_owned()),
        };
        let change = StateChanged::decided(NeedsReview, decision(approved)).unwrap();
        assert_eq!(change.reason, "fine");

        let rejected = Verdict::Rejected {
            reason: "wrong".to_owned(),
        };
        let change = StateChanged::decided(NeedsReview, decision(rejected)).unwrap();
        assert_eq!((change.from, change.to), (NeedsReview, Failed));
        assert_eq!(change.reason, "wrong");
    }

    #[test]
    fn a_decision_needs_a_task_that_needs_review_and_a_reason_that_says_something() {
        let rejected = |reason: &str| {
            decision(Verdict::Rejected {
                reason: reason.to_owned(),
            })
        };
        let error = StateChanged::decided(Passed, rejected("wrong")).unwrap_err();
        assert!(matches!(
            error,
            Error::Transition(TransitionError::InvalidTransition {
                from: Some(Passed),
                trigger: Trigger::Reject
            })
        ));
        let error = StateChanged::decided(NeedsReview, rejected(" ")).unwrap_err();
        assert!(matches!(
            error,
            Error::Transition(TransitionError::MissingReason {
                from: Some(NeedsReview),
                trigger: Trigger::Reject
            })
        ));
        let blank = Verdict::Approved {
            reason: Some(" ".to_owned()),
        };
        let error = StateChanged::decided(NeedsReview, decision(blank)).unwrap_err();
        assert!(matches!(
            error,
            Error::Transition(TransitionError::MissingReason { .. })
        ));
    }

    #[test]
    fn the_store_records_the_reason_of_every_transition() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let task = store
            .create_task(|id| {
                TaskCreated::new(
                    Trigger::RunAtLimit,
                    format!("nook/{id}"),
                    PathBuf::from(format!("/n/worktrees/app/nook-{id}")),
                    "two tasks are running".to_owned(),
                )
                .unwrap()
            })
            .unwrap();
        let steps = [
            (Trigger::SlotFreed, "task 1 finished"),
            (Trigger::PreparationSucceeded, "setup exited with 0"),
            (Trigger::AgentSucceeded, "agent exited with 0"),
            (Trigger::CheckFailed, "check test exited with 1"),
            (Trigger::Clean, "removed by nook clean"),
        ];
        let mut state = task.state;
        for (trigger, reason) in steps {
            let change = StateChanged::new(state, trigger, reason.to_owned()).unwrap();
            state = store.change_state(task.id, change).unwrap().state;
        }
        assert_eq!(state, Cleaned);

        let recorded: Vec<(TaskState, TaskState, String)> = store
            .events(task.id)
            .unwrap()
            .into_iter()
            .filter_map(|recorded| match recorded.event {
                Event::StateChanged(change) => Some((change.from, change.to, change.reason)),
                _ => None,
            })
            .collect();
        let expected: Vec<(TaskState, TaskState, String)> = [
            (Queued, Preparing, "task 1 finished"),
            (Preparing, Running, "setup exited with 0"),
            (Running, Verifying, "agent exited with 0"),
            (Verifying, Failed, "check test exited with 1"),
            (Failed, Cleaned, "removed by nook clean"),
        ]
        .into_iter()
        .map(|(from, to, reason)| (from, to, reason.to_owned()))
        .collect();
        assert_eq!(recorded, expected);
    }

    proptest! {
        #[test]
        fn random_triggers_follow_the_table(
            start in select(vec![Trigger::Run, Trigger::RunAtLimit]),
            triggers in prop::collection::vec(select(Trigger::ALL.to_vec()), 0..40),
        ) {
            let mut state = apply(None, start).unwrap();
            for trigger in triggers {
                match apply(Some(state), trigger) {
                    Ok(to) => {
                        prop_assert_eq!(Some(to), table_row(Some(state), trigger));
                        state = to;
                    }
                    Err(error) => {
                        prop_assert_eq!(table_row(Some(state), trigger), None);
                        let is_invalid_transition =
                            matches!(error, Error::Transition(TransitionError::InvalidTransition { from: Some(from), .. }) if from == state);
                        prop_assert!(is_invalid_transition);
                    }
                }
            }
        }
    }

    #[test]
    fn only_what_the_user_did_is_by_the_user() {
        let by_user = |from, trigger| {
            let change = StateChanged::new(from, trigger, "r".to_owned()).unwrap();
            change.is_by_user(true)
        };
        assert!(by_user(Running, Trigger::Interrupted));
        assert!(by_user(Verifying, Trigger::Interrupted));
        assert!(by_user(Running, Trigger::NothingChanged));
        let unchanged = StateChanged::new(Running, Trigger::NothingChanged, "r".to_owned());
        assert!(!unchanged.unwrap().is_by_user(false), "a fix did nothing");
        assert!(!by_user(Running, Trigger::AgentFailed));
        assert!(!by_user(Running, Trigger::AgentSucceeded));
        assert!(!by_user(Verifying, Trigger::ChecksPassed));
        assert!(!by_user(Verifying, Trigger::CheckFailed));

        let rejected = Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict: Verdict::Rejected {
                reason: "no".to_owned(),
            },
        };
        let change = StateChanged::decided(NeedsReview, rejected).unwrap();
        assert!(change.is_by_user(false));
    }
}
