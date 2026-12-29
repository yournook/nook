//! The task state machine: which triggers move a task to which state.
//!
//! [`next`] holds the whole transition table. Everything else that starts a
//! task or changes its state goes through it, so that [`TaskCreated`] and
//! [`StateChanged`] values built here never describe a transition the table
//! does not allow. Only [`StateChanged::back_to`] does not ask it. The event store does not
//! judge transitions itself.
//!
//! The same table is in `formal/`, where the rules that a task keeps are proved about it, see
//! `docs/task-model.md`.

use std::path::{Path, PathBuf};

use nook_agent::ReachedLimit;
use strum::VariantArray as _;

use crate::Error;
use crate::config::Failure;
use crate::event::{Decision, Retry, StateChanged, TaskCreated, Unused, Verdict};
use crate::issue::Issue;
use crate::limit::GateLimit;
use crate::limit_wait::LimitStep;
use crate::queue::Priority;
use crate::resume::undelivered::is_in_doubt;
use crate::retry_stop::RunEnd;
use crate::task::{StoppedBy, TaskState, TaskTitle};

/// Something that happened to a task and may move it to another state.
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
    /// `nook run` with a free slot.
    Run,
    /// `nook run` at the concurrency limit.
    RunAtLimit,
    /// `nook run --after` a task that is not done.
    RunWaiting,
    /// Every task that a waiting task needs is done.
    DependenciesMet,
    /// A task that a queued task needs is not done anymore, because it runs again or was
    /// closed.
    DependencyOpen,
    /// A slot became free for a queued task.
    SlotFreed,
    /// The user cancelled a task that has not started.
    Cancel,
    /// The worktree was created and setup succeeded.
    PreparationSucceeded,
    /// Creating the worktree or running setup failed.
    PreparationFailed,
    /// The changes of the tasks that it needs conflict, so there is no commit that it could
    /// start at.
    ChangesConflict,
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
    /// The user gave up a task that has not started or has ended.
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
    /// The branch of a task that has ended gets newer changes of the tasks that it needs, and
    /// its checks run again, with a free slot. The user asked for it, or the pull request of a
    /// Passed task would show changes that were merged already.
    Update,
    /// Nook runs the agent of a Failed task, or of one in Error, again by itself, because a
    /// rule says so, with a free slot.
    AutoRetry,
    /// The same if there is no free slot, or something else holds the task back.
    AutoRetryAtLimit,
    /// The user let the agent of a task that has ended go on in the conversation that it had,
    /// with a free slot.
    Resume,
    /// The same if there is no free slot, or something else holds the task back.
    ResumeAtLimit,
    /// What kept the agent of a task from its work is over, and there is a free slot: the limit
    /// of the plan at which it stopped, or too little disk space or memory to start it.
    ConditionMet,
    /// The limit of the plan is over, but there is no free slot, or something else holds the
    /// task back.
    ConditionMetAtLimit,
    /// There is too little disk space or memory to start a queued task. It stays in the queue,
    /// and the reason of the change says what is missing.
    ResourcesLow,
    /// An earlier daemon stopped while the checks of the task ran, and this one runs them again.
    ChecksRestarted,
    /// The agent cannot go on in the conversation in which the user wanted it to, which may show
    /// only after the start. The conversation is gone, or a variable in the environment decides
    /// about the login: without that, it goes on again. The user is asked whether to retry the
    /// task, or to resume it again without the variable. If Nook itself let the agent go on, it
    /// starts a new conversation in the same run instead, without this trigger.
    ConversationGone,
    /// The base branch conflicts with what the agent has just made. Before the gates, Nook asks that
    /// agent once to solve it, in its conversation and in the slot that the task has.
    ConflictToSolve,
    /// The agent that was asked for that failed or did not begin, but everything that there is is
    /// committed. So the gates run on that, and whether the conflict is solved is read from the commits.
    SolvingFailed,
}

impl Trigger {
    /// The name of the trigger, as shown in errors.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// The state that `trigger` moves a task in `from` to, where `None` is a task
/// not yet created.
///
/// Both matches name every case, so a new state or trigger does not compile
/// until it has a place in the table.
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
        SettingsChanged, SignalsFound, SlotFreed, SolvingFailed, Talk, Update,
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
        | CommitFailed | CheckNotStarted | DaemonCrashed => Error,
        Cancel | Clean => Cleaned,
        Drop => Dropped,
        Merge => Merged,
    })
}

/// Whether the table has a row for `from` and `trigger`.
pub(crate) fn allows(from: TaskState, trigger: Trigger) -> bool {
    next(Some(from), trigger).is_ok()
}

/// Every row of the transition table: the state a task is in, where `None` is a
/// task not yet created, the trigger, and the state it moves the task to.
pub fn transitions() -> impl Iterator<Item = (Option<TaskState>, Trigger, TaskState)> {
    let origins = std::iter::once(None).chain(TaskState::VARIANTS.iter().copied().map(Some));
    origins.flat_map(|from| {
        Trigger::VARIANTS
            .iter()
            .filter_map(move |&trigger| Some((from, trigger, next(from, trigger).ok()?)))
    })
}

/// Names the state a transition starts from; `None` is a task not yet created.
fn describe_state(state: Option<TaskState>) -> String {
    match state {
        Some(state) => format!("a {state} task"),
        None => "a new task".to_owned(),
    }
}

/// Checks that `reason` says something, for the error of a transition.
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
    /// A new task that starts in the state `trigger` gives a new task.
    ///
    /// # Errors
    ///
    /// Fails if `trigger` does not start a task or `reason` is blank.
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
            from_file: None,
            reach: None,
            by_lead: None,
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
    pub(crate) fn with_title(self, title: Option<TaskTitle>) -> Self {
        Self { title, ..self }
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
    /// Fails if the table has no row for `from` and `trigger`, or `reason` is blank.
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
            failure: (trigger == Trigger::CheckFailed).then_some(Failure::Check),
            auto_retry: matches!(trigger, Trigger::AutoRetry | Trigger::AutoRetryAtLimit),
            rule: None,
            limit_step: match (from, trigger) {
                // From Queued, it is about the disk space and the memory of the machine.
                (TaskState::Error, Trigger::ConditionMet | Trigger::ConditionMetAtLimit) => {
                    Some(LimitStep::Over)
                }
                _ => None,
            },
            run_end: RunEnd::of(trigger),
            stopped_by: StoppedBy::of(trigger),
            branch_unread: false,
        })
    }

    /// The change that brings a task back to where `stop` had put it, after a
    /// conversation in which nothing happened. It has the reason and the decision of
    /// `stop`, so that a task that a person rejected stays rejected, and its failure, so that
    /// Nook still retries it.
    pub(crate) fn back_to(stop: Self) -> Self {
        Self {
            failure: stop.failure,
            stopped_by: stop.stopped_by,
            branch_unread: false,
            auto_retry: false,
            rule: None,
            limit_step: None,
            run_end: None,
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

    /// This change, after which nobody can say how far the agent came. `logs` is the directory
    /// of its run.
    pub(crate) fn out_of_sight(self, logs: &Path) -> Self {
        Self {
            agent_in_doubt: is_in_doubt(logs),
            ..self
        }
    }

    /// This change with `usage_limit` as the limit at which the agent stopped, if it did at one. That
    /// is known, so the end of the run says nothing about anything else.
    pub(crate) fn with_usage_limit(self, usage_limit: Option<ReachedLimit>) -> Self {
        Self {
            run_end: self.run_end.filter(|_| usage_limit.is_none()),
            usage_limit,
            ..self
        }
    }

    /// This change with `unused` as why nothing came of what the agent was told, if that is so.
    pub(crate) fn with_unused(self, unused: Option<Unused>) -> Self {
        Self { unused, ..self }
    }

    /// This change, which brings a task back to where it was, for an agent that did not start.
    /// `why` is added to the reason, or else nobody would learn it.
    pub(crate) fn without_agent(self, why: &str) -> Self {
        let reason = format!(
            "{}; in the last run, its agent did not start: {why}",
            self.reason
        );
        Self { reason, ..self }.with_unused(Some(Unused::NotStarted))
    }

    /// This change with `failure` as what the agent could fix by itself.
    pub(crate) fn with_failure(self, failure: Option<Failure>) -> Self {
        Self { failure, ..self }
    }

    /// This change of a task whose agent stopped at a limit, after which Nook may resume it if
    /// `waits`.
    pub(crate) fn waiting_for_limit(self, waits: bool) -> Self {
        Self {
            limit_step: waits.then_some(LimitStep::Waits),
            ..self
        }
    }

    /// This change, with whether the agent goes on in the conversation that it had, and whether it
    /// starts a new one if that is gone by then.
    pub(crate) fn resuming(self, resumes: bool, or_anew: bool) -> Self {
        Self {
            resumes,
            or_anew,
            ..self
        }
    }

    /// This change with `more_time` as the new limits of the gates that did not finish.
    #[must_use]
    pub fn with_more_time(self, more_time: Vec<GateLimit>) -> Self {
        Self { more_time, ..self }
    }

    /// This change with `retry` as what the agent runs with again.
    #[must_use]
    pub(crate) fn with_retry(self, retry: Retry) -> Self {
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
    /// Fails if the table has no row for `from` and the decision, or the reason is blank.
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
