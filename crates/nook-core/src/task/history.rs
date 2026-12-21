//! What was recorded about the runs of one task.

use crate::bases::Bases;
use crate::config::Worktree;
use crate::event::{Event, RecordedEvent, StateChanged, WorktreePrepared, current_run};
use crate::judgment::EarlierCheck;
use crate::recheck::earlier_checks;
use crate::requests::Requests;
use crate::task::TaskState;
use crate::transition::Trigger;

/// What was recorded about the runs of a task, up to the one that its events end
/// in.
#[derive(Debug, Default)]
pub(crate) struct History {
    /// The run that the events end in, counted from 1.
    pub(crate) run: u32,
    /// Whether the user talks to the agent on a terminal in the last run.
    pub(crate) interactive: bool,
    /// Whether the task was created for that. A retry runs as the task was created,
    /// also after a conversation.
    pub(crate) created_interactive: bool,
    /// What happens to the task if the run that the events end in changes nothing, if
    /// that is not for the gates to say: it is as it was before the run.
    pub(crate) if_unchanged: Option<Trigger>,
    /// The change that ended the task last, without the runs in which nothing happened.
    pub(crate) stopped: Option<StateChanged>,
    /// What the user asked for in every run.
    pub(crate) requests: Requests,
    /// What the agent of the last run is asked: what the user confirmed for a fix, or else
    /// what they wrote for the run, after what they had asked for before.
    pub(crate) prompt: Option<String>,
    /// What the user wrote for the last run that is no fix. Nook writes most of a fix.
    pub(crate) asked: Option<String>,
    /// The agent of the last run that has one.
    pub(crate) agent: Option<String>,
    /// The commit that the task branch started at. `None` if nook has not
    /// created the branch, or created it before this was recorded.
    pub(crate) base_commit: Option<String>,
    /// The commits of the base branch that the task may have merged since.
    pub(crate) bases: Bases,
    /// How far the worktree is.
    pub(crate) readiness: Readiness,
    /// The settings of the worktree in the last run that recorded them.
    pub(crate) worktree: Option<Worktree>,
    /// What nook put in the worktree.
    pub(crate) placed: Option<WorktreePrepared>,
    /// Every check that ended in an earlier run.
    pub(crate) earlier: Vec<EarlierCheck>,
}

/// How far the worktree of a task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Readiness {
    /// No preparation has succeeded, and the worktree may not exist.
    #[default]
    Unprepared,
    /// The last preparation succeeded.
    Ready,
    /// Dropping the task removed the worktree, and no run has made a new one from
    /// the branch since.
    Removed,
}

impl History {
    /// Reads `events`, which are those of one task.
    pub(crate) fn read(events: &[RecordedEvent]) -> Self {
        let mut history = Self {
            run: current_run(events),
            earlier: earlier_checks(events),
            bases: Bases::read(events),
            ..Self::default()
        };
        for recorded in events {
            match &recorded.event {
                Event::TaskCreated(created) => {
                    history.interactive = created.interactive;
                    history.created_interactive = created.interactive;
                    history.requests = Requests::new(created.prompt.clone());
                    history.prompt.clone_from(&created.prompt);
                    history.asked.clone_from(&created.prompt);
                    history.agent.clone_from(&created.agent);
                }
                Event::StateChanged(change) => {
                    history.interactive = change.interactive().unwrap_or(history.interactive);
                    if change.starts_run() {
                        history.if_unchanged = if_unchanged(change);
                    }
                    if change.to.is_finished() && change.back_from.is_none() {
                        history.stopped = Some(change.clone());
                    }
                    if let Some(retry) = &change.retry {
                        if retry.fix.is_empty() {
                            let asked = retry.prompt.as_deref();
                            history.requests.add(asked);
                            history.prompt = asked.map(|asked| history.requests.text(asked));
                            history.asked.clone_from(&retry.prompt);
                        } else {
                            history.prompt.clone_from(&retry.prompt);
                        }
                        history.agent = Some(retry.agent.clone());
                    }
                    if change.from == TaskState::Preparing {
                        history.readiness = match history.readiness {
                            _ if change.to == TaskState::Running => Readiness::Ready,
                            Readiness::Removed => Readiness::Removed,
                            Readiness::Unprepared | Readiness::Ready => Readiness::Unprepared,
                        };
                    }
                    if change.to == TaskState::Dropped {
                        history.placed = None;
                        history.readiness = if history.base_commit.is_some() {
                            Readiness::Removed
                        } else {
                            Readiness::Unprepared
                        };
                    }
                }
                Event::AgentPrompted(prompted) => history.agent = Some(prompted.agent.clone()),
                Event::WorktreeCreated(created) => {
                    history.base_commit = Some(created.base_commit.clone());
                    if history.readiness == Readiness::Removed {
                        history.readiness = Readiness::Unprepared;
                    }
                }
                // A task from before the event above has at least this one if its
                // agent ended well.
                Event::DiffSummaryRecorded(summary) => {
                    history
                        .base_commit
                        .get_or_insert_with(|| summary.base_commit.clone());
                }
                Event::WorktreePrepared(placed) => history.placed = Some(placed.clone()),
                Event::ConfigRecorded(config) => history.worktree = Some(config.worktree.clone()),
                _ => {}
            }
        }
        history
    }
}

/// What happens to the task if the run that starts with `change` changes nothing.
fn if_unchanged(change: &StateChanged) -> Option<Trigger> {
    let is_fix = { change.retry.as_ref() }.is_some_and(|retry| !retry.fix.is_empty());
    match change.from {
        TaskState::Passed => Some(Trigger::NothingChanged),
        TaskState::Failed if is_fix => Some(Trigger::NothingFixed),
        _ => None,
    }
}
