//! Which step a lead may take by itself for a task that needs a person, see
//! [`LeadMay::small_things`](crate::project::lead_may::LeadMay::small_things).
//!
//! Nook decides that here, and never the lead. One that may judge it could talk itself into anything,
//! or a log that it reads could.

use serde::{Deserialize, Serialize};

use super::{Action, ActionKind, CauseKind, NeedsYou};
use crate::fix;
use crate::status::TaskDetails;
use crate::task::history::History;
use crate::task::{StoppedBy, Task};

/// How often leads may act on one task by themselves, over its whole life.
pub(crate) const STEPS_PER_TASK: usize = 2;

/// A step that a lead may take by itself. There is none that approves, merges, drops, or answers a
/// question for a permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmallStep {
    /// Starts the agent again after an error that was not the fault of the change.
    Retry,
    /// Sends the agent back to the gates that failed, with what the lead found out.
    Fix,
    /// Brings in the new changes of the tasks that it needs, and runs the gates again.
    Update,
}

impl SmallStep {
    /// What a person does who takes the same step.
    fn action(self) -> ActionKind {
        match self {
            Self::Retry => ActionKind::Retry,
            Self::Fix => ActionKind::Fix,
            Self::Update => ActionKind::Update,
        }
    }

    /// The name by which a lead asks for it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Fix => "fix",
            Self::Update => "update",
        }
    }
}

impl CauseKind {
    /// The step that a lead may take for this cause. `None` leaves it to the person. A new cause has to
    /// be named here, so it is never small by accident.
    pub(crate) fn small_step(self) -> Option<SmallStep> {
        match self {
            Self::PreparationFailed | Self::AgentFailed | Self::DaemonStopped => {
                Some(SmallStep::Retry)
            }
            Self::GateFailed => Some(SmallStep::Fix),
            Self::EarlierChanged => Some(SmallStep::Update),
            Self::StuckBehind
            | Self::StartConflict
            | Self::NotPlanned
            | Self::Answer
            | Self::Review
            | Self::NoteLeft
            | Self::NothingChanged
            | Self::ResultChanged
            | Self::Rejected
            | Self::ConversationGone
            | Self::GateTimedOut
            | Self::LimitReached
            | Self::AgentTimedOut
            | Self::StoppedByPerson
            | Self::GitSettingsChanged
            | Self::CommitFailed
            // Only the gates have to run again, and not the agent.
            | Self::GateNotRun
            | Self::Unknown
            | Self::StartFailed
            | Self::UpdateConflict
            | Self::UpdateFailed
            | Self::PullRequestClosed
            | Self::PullRequestMerged
            | Self::NotClosed
            | Self::PullRequestConflict
            | Self::ChangesRequested
            | Self::CiFailed
            | Self::CiCutOff
            | Self::PushFailed => None,
        }
    }
}

/// What decides about the step of a lead, apart from the causes.
#[expect(clippy::struct_excessive_bools, reason = "each is one rule")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// Whether a person was to talk to the agent, or did last. One that works alone is not what they
    /// asked for.
    pub(crate) talks: bool,
    /// Whether the run ended so that Nook starts no other one by itself: a process of it may still run,
    /// nobody knows whether it changed settings of Git, or the person stopped the task before the end
    /// was recorded.
    pub(crate) is_unclear: bool,
    /// Whether Nook knows of something already that a person has to look at once the gates pass.
    pub(crate) has_signals: bool,
    /// Whether a person has made commits on the branch that no agent has worked on since.
    pub(crate) by_hand: bool,
    /// Whether a protected setting of Git changed in the last run.
    pub(crate) changed_settings: bool,
    /// Whether the agent of a fix would get something else to correct than failed gates.
    pub(crate) has_other_faults: bool,
    /// Whether Nook has stopped the automatic retries of the project.
    pub(crate) retries_stopped: bool,
    /// How many steps leads have taken for the task.
    pub(crate) had: usize,
}

impl Facts {
    /// What the task itself says, of which these are the `details`. The other facts are not set.
    pub(crate) fn of(task: &Task, history: &History, details: &TaskDetails) -> Self {
        // A gate can have failed before the stop. Then only `interrupted` says it.
        let was_stopped = { history.stopped.as_ref() }.is_some_and(|it| it.change.interrupted);
        let had_agent = matches!(task.stopped_by, Some(StoppedBy::Agent | StoppedBy::Daemon));
        Self {
            talks: history.was_created_to_talk() || history.talks(),
            is_unclear: was_stopped || had_agent && task.retries.failure().is_none(),
            by_hand: task.by_hand.is_some() || task.retries.by_hand(),
            changed_settings: task.retries.changed_settings(),
            has_other_faults: !fix::only_gates_failed(details),
            had: history.steps_of_leads,
            ..Self::default()
        }
    }
}

/// The step that a lead may take now for a task that `needs` a person.
///
/// # Errors
///
/// Fails with why it is for the person, a clause.
pub(crate) fn offered(needs: &NeedsYou, facts: Facts) -> Result<SmallStep, String> {
    let mut step = None;
    for cause in &needs.causes {
        let small = cause.kind.small_step();
        let Some(small) = small.filter(|it| step.is_none_or(|step| step == *it)) else {
            return Err(format!("only a person decides about this: {}", cause.text));
        };
        step = Some(small);
    }
    let step = step.ok_or("nothing is wrong with it")?;
    let runs_agent = step != SmallStep::Update;
    let why_not = [
        (
            facts.had >= STEPS_PER_TASK,
            "leads have acted on it twice already, and never do a third time",
        ),
        (facts.by_hand, "a person has made commits on its branch"),
        (
            facts.changed_settings,
            "a protected setting of Git changed while it ran",
        ),
        (
            runs_agent && facts.talks,
            "it is a conversation with the person",
        ),
        (
            runs_agent && facts.is_unclear,
            "Nook starts no other run by itself after such an end",
        ),
        (
            runs_agent && facts.has_signals,
            "a person has to look at it in any case, such as at a protected file, a high risk, or a \
             note of its agent",
        ),
        (
            runs_agent && facts.retries_stopped,
            "Nook has stopped the automatic retries of the project, because too many failed",
        ),
        (
            step == SmallStep::Fix && facts.has_other_faults,
            "something else than a gate is wrong with it too",
        ),
    ];
    if let Some((_, why)) = why_not.into_iter().find(|(is_so, _)| *is_so) {
        return Err(why.to_owned());
    }
    // What the settings or a full disk refuse is there as another action.
    let is_it = |action: &Action| action.kind == step.action();
    if !needs.actions.iter().any(is_it) {
        return Err(format!(
            "`{}` would help, but Nook refuses that now",
            step.name()
        ));
    }
    Ok(step)
}

#[cfg(test)]
mod tests;
