//! What a retry of a task starts from: the runs that it already had.
//!
//! A retry runs the agent again in the worktree of the task, on top of what is
//! there: the commits of earlier runs, and the changes that an agent or a person
//! left. The worktree is prepared again only if no run has finished preparing it.
//! A task that was dropped has only its branch, so it gets a new worktree from that.
//! The first run of a task is read in the same way, and finds nothing.

mod error;
pub(crate) mod event;
pub(crate) mod protocol;

use std::path::{Path, PathBuf};

pub use error::RetryError;

use crate::Error;
use crate::bases::Bases;
use crate::branch::{BranchError, resolve_branch};
use crate::config::{LoadedConfig, Worktree};
use crate::event::{Event, RecordedEvent, StateChanged, WorktreePrepared, current_run};
use crate::git::git_line;
use crate::judgment::EarlierCheck;
use crate::prepared;
use crate::recheck::earlier_checks;
use crate::requests::Requests;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
#[cfg(doc)]
use crate::task_git::TaskGitError;
use crate::transition::Trigger;
use crate::worktree::has_worktree;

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
    worktree: Option<Worktree>,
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

/// What a run starts from in the repository.
#[derive(Debug)]
pub(crate) enum Found {
    /// No run has created a branch or a worktree yet.
    Nothing,
    /// The worktree that an earlier run left.
    Worktree {
        /// The commit that the branch started at.
        base_commit: String,
    },
    /// Only the branch, because the worktree was removed when the task was dropped.
    Branch {
        /// The commit that the branch started at.
        base_commit: String,
    },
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

    /// Whether the worktree can be used as it is.
    pub(crate) fn is_ready(&self) -> bool {
        self.readiness == Readiness::Ready
    }

    /// `loaded` with the settings that say what is in the worktree: those that it
    /// was prepared with, or else those of `loaded` with the files and links that
    /// an unfinished preparation left. Those must not be committed either.
    pub(crate) fn settings(&self, loaded: &LoadedConfig) -> LoadedConfig {
        let mut loaded = loaded.clone();
        let current = &mut loaded.config.worktree;
        if self.is_ready() {
            if let Some(worktree) = &self.worktree {
                current.clone_from(worktree);
            }
        } else if let Some(placed) = &self.placed {
            prepared::add_paths(current, placed);
        }
        loaded
    }

    /// Finds what a run that is over left: the worktree, or only the branch if the
    /// task was dropped since.
    ///
    /// `repo` is any path inside the repository, `index` as for [`TaskGit::open`],
    /// and `base` the branch that a task starts from now. The caller holds the
    /// [`ProjectLock`](crate::lock::ProjectLock).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`TaskGit::reopen`], among them
    /// [`TaskGitError::WorktreeGone`], [`TaskGitError::NotOnTaskBranch`] if another branch or
    /// none is checked out, and [`BranchError::BranchNotFound`] or
    /// [`RetryError::DroppedBranchGone`] if the task branch is gone.
    pub(crate) fn find_worktree(
        &self,
        repo: &Path,
        task: &Task,
        index: PathBuf,
        base: &str,
    ) -> Result<Found, Error> {
        let is_listed = has_worktree(repo, task)?;
        if let Some(base_commit) = &self.base_commit
            && self.readiness == Readiness::Removed
            && !is_listed
        {
            return match resolve_branch(repo, &task.branch) {
                Ok(_) => Ok(Found::Branch {
                    base_commit: base_commit.clone(),
                }),
                Err(Error::Branch(BranchError::BranchNotFound { branch })) => {
                    Err(RetryError::DroppedBranchGone {
                        id: task.id,
                        branch,
                    }
                    .into())
                }
                Err(error) => Err(error),
            };
        }
        if !(self.base_commit.is_some() || self.is_ready() || is_listed) {
            return Ok(Found::Nothing);
        }
        TaskGit::reopen(task.id, repo, &task.worktree, index)?.ensure_on_branch(&task.branch)?;
        let head = resolve_branch(repo, &task.branch)?;
        if let Some(commit) = &self.base_commit {
            return Ok(Found::Worktree {
                base_commit: commit.clone(),
            });
        }
        // Not recorded, because the task is older or the daemon was killed right
        // after it had created the worktree.
        let base_head = resolve_branch(repo, base)?;
        git_line(repo, &["merge-base", &head, &base_head])?
            .map(|base_commit| Found::Worktree { base_commit })
            .ok_or_else(|| Error::Git {
                command: format!("merge-base {head} {base_head}"),
                detail: "the branches have no common commit".to_owned(),
            })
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

/// Fails unless the agent of `task` may run again: the task failed, ended in an
/// error, or was dropped.
///
/// # Errors
///
/// Returns [`RetryError::NotRetryable`].
pub(crate) fn ensure_retryable(task: &Task) -> Result<(), Error> {
    match task.state {
        TaskState::Failed | TaskState::Error | TaskState::Dropped => Ok(()),
        state => Err(RetryError::NotRetryable { id: task.id, state }.into()),
    }
}
