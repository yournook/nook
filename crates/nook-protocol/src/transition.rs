//! [`next`] holds the whole transition table. Everything that starts a task or changes its state
//! goes through it, except for [`StateChanged::back_to`]. The event store does not judge
//! transitions itself.
//!
//! The same table is in `formal/`, where the rules that a task keeps are proved about it, see
//! `docs/task-model.md`.

use std::path::PathBuf;

use nook_agent::ReachedLimit;
use strum::VariantArray as _;

use crate::Error;
use crate::config::Failure;
use crate::event::{Decision, Retry, StateChanged, TaskCreated, Unused, Verdict};
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::limit_wait::LimitStep;
use crate::queue::Priority;
use crate::task::{StoppedBy, TaskState, TaskTitle};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    strum::Display,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[strum(serialize_all = "snake_case")]
pub enum Trigger {
    Run,
    RunAtLimit,
    /// `nook run --after` a task that is not done.
    RunWaiting,
    DependenciesMet,
    /// A task that a queued task needs runs again or was closed.
    DependencyOpen,
    SlotFreed,
    /// It has not started.
    Cancel,
    PreparationSucceeded,
    PreparationFailed,
    /// The changes of the tasks that it needs conflict, so it has no commit to start at.
    ChangesConflict,
    AgentSucceeded,
    /// It could not be started, exited with a non-zero code, or was killed by a signal.
    AgentFailed,
    AgentTimedOut,
    Interrupted,
    /// A shared Git setting changed, or a ref became an alias of the task branch.
    SettingsChanged,
    CommitFailed,
    ChecksPassed,
    SignalsFound,
    /// A check failed or timed out.
    CheckFailed,
    /// A check could not be started, or it ended without a usable result.
    CheckNotStarted,
    /// No check failed, but the agent ended because its time was nearly over, without saying that
    /// everything is done. Nook goes on with it by itself, as after [`Trigger::AgentTimedOut`]. If
    /// no rule lets it, a person looks at the task instead, and this is not the trigger.
    WorkUnfinished,
    Approve,
    Reject,
    Clean,
    Drop,
    /// GitHub merged the pull request. After an error, the user decides, because the worktree can
    /// hold what was never checked.
    Merge,
    /// The daemon found the task active on startup.
    DaemonCrashed,
    Recheck,
    Retry,
    RetryAtLimit,
    /// With or without a free slot.
    Talk,
    /// A conversation that was started on a Passed task changed nothing. The caller knows where it
    /// was started; the table does not.
    NothingChanged,
    Fix,
    FixAtLimit,
    /// The agent that was to fix a Failed task changed nothing. The caller knows where it was
    /// started; the table does not.
    NothingFixed,
    /// The user asked for the newer changes of the tasks that it needs, or the pull request of a
    /// Passed task would show changes that were merged already.
    Update,
    /// A rule lets Nook do this by itself for a task that is Failed or in Error.
    AutoRetry,
    /// There is no free slot, or something else holds the task back.
    AutoRetryAtLimit,
    Resume,
    ResumeAtLimit,
    /// What kept the agent from its work is over: the limit of the plan at which it stopped, or too
    /// little disk space or memory to start it.
    ConditionMet,
    /// The limit of the plan is over, but there is no free slot, or something else is in the way.
    ConditionMetAtLimit,
    /// There is too little disk space or memory. The task stays in the queue, and the reason of the
    /// change says what is missing.
    ResourcesLow,
    /// An earlier daemon stopped while the checks ran.
    ChecksRestarted,
    /// The conversation is gone, or a variable in the environment decides about the login: without
    /// that, it goes on again. This may show only after the start. If Nook itself let the agent go
    /// on, it starts a new conversation in the same run instead, without this trigger.
    ConversationGone,
    /// The base branch conflicts with what the agent has just made. Nook asks that agent once to
    /// solve it, in its conversation and in the slot that the task has.
    ConflictToSolve,
    /// The agent that was to solve the conflict failed, but everything is committed. So the gates
    /// run on the commits, which also show whether the conflict is solved.
    SolvingFailed,
}

impl Trigger {
    /// As shown in errors.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// The state `None` is a task not yet created.
///
/// Both matches name every case, so a new state or trigger does not compile until it has a place in
/// the table.
#[expect(clippy::too_many_lines, reason = "it is the whole transition table")]
fn next(from: Option<TaskState>, trigger: Trigger) -> Result<TaskState, Error> {
    use TaskState::{
        Cleaned, Dropped, Error, Failed, Merged, NeedsReview, Passed, Preparing, Queued, Running,
        Verifying, Waiting,
    };
    use Trigger::{
        AgentFailed, AgentSucceeded, AgentTimedOut, Approve, AutoRetry, AutoRetryAtLimit, Cancel,
        ChangesConflict, CheckFailed, CheckNotStarted, ChecksPassed, ChecksRestarted, Clean,
        CommitFailed, ConditionMet, ConditionMetAtLimit, ConflictToSolve, ConversationGone,
        DaemonCrashed, DependenciesMet, DependencyOpen, Drop, Fix, FixAtLimit, Interrupted, Merge,
        NothingChanged, NothingFixed, PreparationFailed, PreparationSucceeded, Recheck, Reject,
        ResourcesLow, Resume, ResumeAtLimit, Retry, RetryAtLimit, Run, RunAtLimit, RunWaiting,
        SettingsChanged, SignalsFound, SlotFreed, SolvingFailed, Talk, Update, WorkUnfinished,
    };

    let accepted = match from {
        None => matches!(trigger, Run | RunAtLimit | RunWaiting),
        Some(Waiting) => matches!(trigger, DependenciesMet | Cancel | Drop),
        Some(Queued) => matches!(
            trigger,
            SlotFreed | DependencyOpen | Cancel | Drop | ConditionMet | ResourcesLow
        ),
        Some(Preparing) => matches!(
            trigger,
            PreparationSucceeded
                | PreparationFailed
                | ChangesConflict
                | Interrupted
                | DaemonCrashed
                | ConversationGone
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
                | SolvingFailed
                | ConversationGone
        ),
        Some(Verifying) => matches!(
            trigger,
            SettingsChanged
                | CommitFailed
                | ChecksPassed
                | SignalsFound
                | CheckFailed
                | CheckNotStarted
                | WorkUnfinished
                | Interrupted
                | DaemonCrashed
                | ChecksRestarted
                | ConflictToSolve
        ),
        Some(NeedsReview) => matches!(
            trigger,
            Approve
                | Reject
                | Clean
                | Drop
                | Merge
                | Recheck
                | Talk
                | Fix
                | FixAtLimit
                | Update
                | Resume
                | ResumeAtLimit
        ),
        Some(Passed) => matches!(
            trigger,
            Clean
                | Drop
                | Merge
                | Recheck
                | Talk
                | Fix
                | FixAtLimit
                | Update
                | Resume
                | ResumeAtLimit
        ),
        Some(Failed) => matches!(
            trigger,
            Clean
                | Drop
                | Merge
                | Recheck
                | Retry
                | RetryAtLimit
                | Talk
                | Fix
                | FixAtLimit
                | Update
                | AutoRetry
                | AutoRetryAtLimit
                | Resume
                | ResumeAtLimit
        ),
        Some(Error) => matches!(
            trigger,
            Clean
                | Drop
                | Recheck
                | Retry
                | RetryAtLimit
                | Talk
                | AutoRetry
                | AutoRetryAtLimit
                | Resume
                | ResumeAtLimit
                | ConditionMet
                | ConditionMetAtLimit
        ),
        Some(Cleaned | Merged) => false,
        Some(Dropped) => matches!(trigger, Retry | RetryAtLimit | Resume | ResumeAtLimit),
    };
    if !accepted {
        return Err(crate::Error::other(format!(
            "{} cannot take the trigger {trigger}",
            describe_state(from)
        )));
    }
    Ok(match trigger {
        Run | Retry | Fix | SlotFreed | AutoRetry | Resume | ConditionMet => Preparing,
        RunWaiting | DependencyOpen | ChangesConflict => Waiting,
        RunAtLimit | RetryAtLimit | FixAtLimit | DependenciesMet | AutoRetryAtLimit
        | ResumeAtLimit | ConditionMetAtLimit | ResourcesLow => Queued,
        PreparationSucceeded | Talk | ConflictToSolve => Running,
        AgentSucceeded | SolvingFailed | Recheck | Update | ChecksRestarted => Verifying,
        ChecksPassed | Approve | NothingChanged => Passed,
        SignalsFound => NeedsReview,
        CheckFailed | Reject | NothingFixed | ConversationGone => Failed,
        PreparationFailed | AgentFailed | AgentTimedOut | Interrupted | SettingsChanged
        | CommitFailed | CheckNotStarted | WorkUnfinished | DaemonCrashed => Error,
        Cancel | Clean => Cleaned,
        Drop => Dropped,
        Merge => Merged,
    })
}

#[must_use]
pub fn allows(from: TaskState, trigger: Trigger) -> bool {
    next(Some(from), trigger).is_ok()
}

/// Each row of the table: the state a task is in, where `None` is a task not yet created, the
/// trigger, and the next state.
pub fn transitions() -> impl Iterator<Item = (Option<TaskState>, Trigger, TaskState)> {
    let origins = std::iter::once(None).chain(TaskState::VARIANTS.iter().copied().map(Some));
    origins.flat_map(|from| {
        Trigger::VARIANTS
            .iter()
            .filter_map(move |&trigger| Some((from, trigger, next(from, trigger).ok()?)))
    })
}

fn describe_state(state: Option<TaskState>) -> String {
    match state {
        Some(state) => format!("a {state} task"),
        None => "a new task".to_owned(),
    }
}

fn require_reason(
    from: Option<TaskState>,
    trigger: Trigger,
    reason: String,
) -> Result<String, Error> {
    if reason.trim().is_empty() {
        return Err(Error::other(format!(
            "the trigger {trigger} for {} needs a reason",
            describe_state(from)
        )));
    }
    Ok(reason)
}

impl TaskCreated {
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
            by_label: false,
            after: Vec::new(),
            blocked_by: Vec::new(),
            priority: Priority::Normal,
            started_by: None,
            holds_merge: false,
        })
    }

    #[must_use]
    pub fn with_agent(self, agent: String) -> Self {
        Self {
            agent: Some(agent),
            ..self
        }
    }

    #[must_use]
    pub fn with_prompt(self, prompt: String) -> Self {
        Self {
            prompt: Some(prompt),
            ..self
        }
    }

    #[must_use]
    pub fn with_issue(self, issue: Option<Issue>) -> Self {
        Self { issue, ..self }
    }

    #[must_use]
    pub fn with_title(self, title: Option<TaskTitle>) -> Self {
        Self { title, ..self }
    }

    #[must_use]
    pub fn interactive(self) -> Self {
        Self {
            interactive: true,
            ..self
        }
    }
}

impl StateChanged {
    pub fn new(from: TaskState, trigger: Trigger, reason: String) -> Result<Self, Error> {
        let to = next(Some(from), trigger)?;
        Ok(Self {
            from,
            to,
            reason: require_reason(Some(from), trigger, reason)?,
            decision: None,
            retry: None,
            interrupted: trigger == Trigger::Interrupted,
            resumes: matches!(trigger, Trigger::Resume | Trigger::ResumeAtLimit),
            or_anew: false,
            conversation_gone: trigger == Trigger::ConversationGone,
            agent_in_doubt: false,
            back_from: None,
            more_time: Vec::new(),
            usage_limit: None,
            unused: None,
            failure: match trigger {
                Trigger::CheckFailed => Some(Failure::Check),
                Trigger::WorkUnfinished => Some(Failure::Timeout),
                _ => None,
            },
            auto_retry: matches!(trigger, Trigger::AutoRetry | Trigger::AutoRetryAtLimit),
            auto_update: false,
            limit_step: match (from, trigger) {
                // From Queued, it is about the disk space and the memory of the machine.
                (TaskState::Error, Trigger::ConditionMet | Trigger::ConditionMetAtLimit) => {
                    Some(LimitStep::Over)
                }
                _ => None,
            },
            stopped_by: StoppedBy::of(trigger),
        })
    }

    /// This is for a conversation in which nothing happened. The change has the reason and the
    /// decision of `stop`, so that a task that a person rejected stays rejected, and its failure,
    /// so that Nook still retries it.
    #[must_use]
    pub fn back_to(stop: Self) -> Self {
        Self {
            failure: stop.failure,
            stopped_by: stop.stopped_by,
            auto_retry: false,
            auto_update: false,
            limit_step: None,
            back_from: Some(stop.previous_state()),
            from: TaskState::Running,
            to: stop.to,
            reason: stop.reason,
            decision: stop.decision,
            retry: None,
            interrupted: false,
            resumes: false,
            or_anew: false,
            conversation_gone: false,
            agent_in_doubt: false,
            more_time: Vec::new(),
            usage_limit: None,
            unused: None,
        }
    }

    #[must_use]
    pub fn with_usage_limit(self, usage_limit: Option<ReachedLimit>) -> Self {
        Self {
            usage_limit,
            ..self
        }
    }

    #[must_use]
    pub fn with_unused(self, unused: Option<Unused>) -> Self {
        Self { unused, ..self }
    }

    /// This is for an agent that did not start. `why` is added to the reason, or else nobody would
    /// learn it.
    #[must_use]
    pub fn without_agent(self, why: &str) -> Self {
        let reason = format!(
            "{}; in the last run, its agent did not start: {why}",
            self.reason
        );
        Self { reason, ..self }.with_unused(Some(Unused::NotStarted))
    }

    #[must_use]
    pub fn with_failure(self, failure: Option<Failure>) -> Self {
        Self { failure, ..self }
    }

    /// The agent stopped at a limit. Nook may resume the task if `waits`.
    #[must_use]
    pub fn waiting_for_limit(self, waits: bool) -> Self {
        Self {
            limit_step: waits.then_some(LimitStep::Waits),
            ..self
        }
    }

    /// With `or_anew`, the agent starts a new conversation if the old one is gone by then.
    #[must_use]
    pub fn resuming(self, resumes: bool, or_anew: bool) -> Self {
        Self {
            resumes,
            or_anew,
            ..self
        }
    }

    #[must_use]
    pub fn with_auto_update(self, auto_update: bool) -> Self {
        Self {
            auto_update,
            ..self
        }
    }

    #[must_use]
    pub fn with_more_time(self, more_time: Vec<GateLimit>) -> Self {
        Self { more_time, ..self }
    }

    #[must_use]
    pub fn with_retry(self, retry: Retry) -> Self {
        Self {
            retry: Some(retry),
            ..self
        }
    }

    /// The reason is the one the person gave, or says that the user approved if an approval has
    /// none.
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
mod tests;
