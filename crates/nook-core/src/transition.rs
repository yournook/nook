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
use crate::task::{TaskState, TaskTitle};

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
        CommitFailed, ConditionMet, ConditionMetAtLimit, ConversationGone, DaemonCrashed,
        DependenciesMet, DependencyOpen, Drop, Fix, FixAtLimit, Interrupted, Merge, NothingChanged,
        NothingFixed, PreparationFailed, PreparationSucceeded, Recheck, Reject, ResourcesLow,
        Resume, ResumeAtLimit, Retry, RetryAtLimit, Run, RunAtLimit, RunWaiting, SettingsChanged,
        SignalsFound, SlotFreed, Talk, Update,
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
            Clean | Drop | Merge | Talk | Fix | FixAtLimit | Update | Resume | ResumeAtLimit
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
        PreparationSucceeded | Talk => Running,
        AgentSucceeded | Recheck | Update | ChecksRestarted => Verifying,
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
        })
    }

    /// The change that brings a task back to where `stop` had put it, after a
    /// conversation in which nothing happened. It has the reason and the decision of
    /// `stop`, so that a task that a person rejected stays rejected, and its failure, so that
    /// Nook still retries it.
    pub(crate) fn back_to(stop: Self) -> Self {
        Self {
            failure: stop.failure,
            auto_retry: false,
            rule: None,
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

    /// This change, after which nobody can say how far the agent came. `logs` is the directory
    /// of its run.
    pub(crate) fn out_of_sight(self, logs: &Path) -> Self {
        Self {
            agent_in_doubt: is_in_doubt(logs),
            ..self
        }
    }

    /// This change with `usage_limit` as the limit at which the agent stopped.
    pub(crate) fn with_usage_limit(self, usage_limit: Option<ReachedLimit>) -> Self {
        Self {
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
mod tests {
    use std::collections::{BTreeSet, HashSet};
    use std::path::{Path, PathBuf};
    use strum::VariantArray as _;

    use nook_test_support::TempHome;
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::{Trigger, transitions};
    use crate::Error;
    use crate::event::{Decider, Decision, Event, StateChanged, TaskCreated, Verdict};
    use crate::paths::NookDir;
    use crate::store::EventStore;
    use crate::task::TaskState::{
        self, Cleaned, Dropped, Error as Errored, Failed, Merged, NeedsReview, Passed, Preparing,
        Queued, Running, Verifying, Waiting,
    };

    /// The transition table of issue #8, row by row, with the crash recovery
    /// rows of issue #12, the changed settings of issue #34, and the interruption of
    /// every active state of issue #24, Needs review of issue #69, the recheck of
    /// issue #79, the retry of issue #80, the drop of issue #104, the conversation of
    /// issue #108, the merge of issue #111, the fix of issue #145, the waiting for other
    /// tasks of issue #320, the update of issue #332, the fix of its conflicts of issue #427,
    /// and the runs that go on or start again without a new task, of issue #478.
    const TABLE: [(Option<TaskState>, Trigger, TaskState); 86] = [
        (None, Trigger::Run, Preparing),
        (None, Trigger::RunAtLimit, Queued),
        (None, Trigger::RunWaiting, Waiting),
        (Some(Waiting), Trigger::DependenciesMet, Queued),
        (Some(Waiting), Trigger::Cancel, Cleaned),
        (Some(Waiting), Trigger::Drop, Dropped),
        (Some(Queued), Trigger::DependencyOpen, Waiting),
        (Some(Preparing), Trigger::ChangesConflict, Waiting),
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
        (Some(NeedsReview), Trigger::Fix, Preparing),
        (Some(NeedsReview), Trigger::FixAtLimit, Queued),
        (Some(Passed), Trigger::Fix, Preparing),
        (Some(Passed), Trigger::FixAtLimit, Queued),
        (Some(Failed), Trigger::Fix, Preparing),
        (Some(Failed), Trigger::FixAtLimit, Queued),
        (Some(Running), Trigger::NothingFixed, Failed),
        (Some(NeedsReview), Trigger::Update, Verifying),
        (Some(Passed), Trigger::Update, Verifying),
        (Some(Failed), Trigger::Update, Verifying),
        (Some(Failed), Trigger::AutoRetry, Preparing),
        (Some(Failed), Trigger::AutoRetryAtLimit, Queued),
        (Some(Errored), Trigger::AutoRetry, Preparing),
        (Some(Errored), Trigger::AutoRetryAtLimit, Queued),
        (Some(NeedsReview), Trigger::Resume, Preparing),
        (Some(NeedsReview), Trigger::ResumeAtLimit, Queued),
        (Some(Passed), Trigger::Resume, Preparing),
        (Some(Passed), Trigger::ResumeAtLimit, Queued),
        (Some(Failed), Trigger::Resume, Preparing),
        (Some(Failed), Trigger::ResumeAtLimit, Queued),
        (Some(Errored), Trigger::Resume, Preparing),
        (Some(Errored), Trigger::ResumeAtLimit, Queued),
        (Some(Dropped), Trigger::Resume, Preparing),
        (Some(Dropped), Trigger::ResumeAtLimit, Queued),
        (Some(Queued), Trigger::ConditionMet, Preparing),
        (Some(Errored), Trigger::ConditionMet, Preparing),
        (Some(Errored), Trigger::ConditionMetAtLimit, Queued),
        (Some(Queued), Trigger::ResourcesLow, Queued),
        (Some(Verifying), Trigger::ChecksRestarted, Verifying),
        (Some(Preparing), Trigger::ConversationGone, Failed),
        (Some(Running), Trigger::ConversationGone, Failed),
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
        std::iter::once(None).chain(TaskState::VARIANTS.iter().copied().map(Some))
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
            for &trigger in Trigger::VARIANTS {
                if table_row(from, trigger).is_some() {
                    continue;
                }
                rejected += 1;
                let error = apply(from, trigger).unwrap_err();
                let task = from.map_or("a new task".to_owned(), |from| format!("a {from} task"));
                assert_eq!(
                    error.to_string(),
                    format!("{task} cannot take the trigger {trigger}")
                );
            }
        }
        assert_eq!(
            rejected,
            origins().count() * Trigger::VARIANTS.len() - TABLE.len()
        );
    }

    /// The entries of the table in `formal/` that the code does not have yet, because a later
    /// issue adds them. An entry that the code has does not belong here.
    const OPEN: [&str; 0] = [];

    /// What is different between the lines of the two tables and is not named in `open`, and
    /// what is named there without being open. A line that refuses a trigger is open if `open`
    /// has the state or the trigger in it that the code does not know.
    fn differences(in_lean: &str, in_rust: &str, open: &[&str]) -> Vec<String> {
        let lean: BTreeSet<&str> = in_lean.lines().collect();
        let rust: BTreeSet<&str> = in_rust.lines().collect();
        let open_names: HashSet<&str> = open.iter().flat_map(|line| line.split(' ')).collect();
        let known: HashSet<&str> = rust.iter().flat_map(|line| line.split(' ')).collect();
        let is_open = |line: &str| {
            if !line.ends_with(" -") {
                return open.contains(&line);
            }
            let names = line.split(' ').filter(|name| !known.contains(name));
            let unknown: Vec<&str> = names.collect();
            !unknown.is_empty() && unknown.iter().all(|name| open_names.contains(name))
        };
        let missing = lean.difference(&rust).filter(|line| !is_open(line));
        let added = rust.difference(&lean);
        let not_open = { open.iter() }.filter(|line| !lean.contains(*line) || rust.contains(*line));
        missing
            .map(|line| format!("only in Lean: {line}"))
            .chain(added.map(|line| format!("only in Rust: {line}")))
            .chain(not_open.map(|line| format!("not open: {line}")))
            .collect()
    }

    #[test]
    fn an_entry_that_only_one_table_has_is_found_unless_it_is_named_as_open() {
        let rust = "new run queued\nnew drop -\nqueued run -\nqueued drop dropped";
        let lean = "new run queued\nnew drop -\nqueued run -\nqueued drop dropped\n\
                    waiting run -\nwaiting drop dropped\nnew wait waiting\nqueued wait -";
        let open = ["waiting drop dropped", "new wait waiting"];
        let none: [&str; 0] = [];
        assert_eq!(differences(lean, rust, &open), none);
        assert_eq!(differences(rust, rust, &[]), none);

        assert_eq!(
            differences(lean, rust, &open[..1]),
            [
                "only in Lean: new wait waiting",
                "only in Lean: queued wait -"
            ]
        );
        assert_eq!(
            differences(rust, rust, &["queued drop dropped"]),
            ["not open: queued drop dropped"]
        );
        assert_eq!(
            differences(rust, rust, &["new wait waiting"]),
            ["not open: new wait waiting"]
        );
        let other = rust.replace("new drop -", "new drop dropped");
        assert_eq!(
            differences(lean, &other, &open),
            ["only in Lean: new drop -", "only in Rust: new drop dropped"]
        );
    }

    /// The rules of a task are proved about the table in `formal/`, which Lean writes into
    /// this file. A line there is a state, a trigger, and the next state.
    #[test]
    fn the_table_is_the_one_that_the_proofs_are_about() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../formal/table.txt");
        let in_lean = std::fs::read_to_string(file).unwrap();
        let in_rust: Vec<String> = origins()
            .flat_map(|from| {
                Trigger::VARIANTS
                    .iter()
                    .map(move |&trigger| (from, trigger))
            })
            .map(|(from, trigger)| {
                let start = from.map_or("new", TaskState::as_str);
                let to = apply(from, trigger).map_or("-", TaskState::as_str);
                format!("{start} {trigger} {to}")
            })
            .collect();
        let differences = differences(&in_lean, &in_rust.join("\n"), &OPEN);
        assert!(
            differences.is_empty(),
            "{differences:#?}\ndocs/task-model.md says how to change both"
        );
    }

    #[test]
    fn a_task_starts_only_in_waiting_queued_or_preparing() {
        let starts: HashSet<TaskState> = Trigger::VARIANTS
            .iter()
            .filter_map(|&trigger| apply(None, trigger).ok())
            .collect();
        for &state in TaskState::VARIANTS {
            assert_eq!(
                starts.contains(&state),
                matches!(state, Waiting | Queued | Preparing),
                "{state} as an initial state"
            );
        }
    }

    #[test]
    fn only_a_new_reason_to_wait_and_checks_that_run_again_leave_the_state_as_it_is() {
        let stays: Vec<(TaskState, Trigger)> = { transitions() }
            .filter(|&(from, _, to)| from == Some(to))
            .map(|(_, trigger, to)| (to, trigger))
            .collect();
        assert_eq!(
            stays,
            [
                (Queued, Trigger::ResourcesLow),
                (Verifying, Trigger::ChecksRestarted)
            ]
        );
    }

    #[test]
    fn a_change_says_whether_the_user_resumed_the_task_with_it() {
        for (from, trigger, _) in transitions() {
            let Some(from) = from else { continue };
            let change = StateChanged::new(from, trigger, "r".to_owned()).unwrap();
            let resumes = [Trigger::Resume, Trigger::ResumeAtLimit].contains(&trigger);
            assert_eq!(change.resumes, resumes, "{from} on {trigger}");
            assert!(!StateChanged::back_to(change).resumes, "{from} {trigger}");
        }
    }

    #[test]
    fn a_blank_reason_is_rejected() {
        for reason in ["", "  \n"] {
            let error =
                StateChanged::new(Running, Trigger::AgentSucceeded, reason.to_owned()).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "the trigger {} for a running task needs a reason",
                    Trigger::AgentSucceeded
                )
            );
            let error = TaskCreated::new(
                Trigger::Run,
                "b".to_owned(),
                PathBuf::from("/w"),
                reason.to_owned(),
            )
            .unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("the trigger {} for a new task needs a reason", Trigger::Run)
            );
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
        assert_eq!(
            error.to_string(),
            "a passed task cannot take the trigger reject"
        );
        let error = StateChanged::decided(NeedsReview, rejected(" ")).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("the trigger reject for a {NeedsReview} task needs a reason")
        );
        let blank = Verdict::Approved {
            reason: Some(" ".to_owned()),
        };
        let error = StateChanged::decided(NeedsReview, decision(blank)).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("the trigger approve for a {NeedsReview} task needs a reason")
        );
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
            start in select(vec![Trigger::Run, Trigger::RunAtLimit, Trigger::RunWaiting]),
            triggers in prop::collection::vec(select(Trigger::VARIANTS.to_vec()), 0..40),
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
                        prop_assert_eq!(
                            error.to_string(),
                            format!("a {state} task cannot take the trigger {trigger}")
                        );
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
