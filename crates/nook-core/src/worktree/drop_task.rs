//! Giving up a task: removing its worktree and keeping its branch, with
//! everything that was not committed yet. A task whose pull request was merged is closed in
//! the same way, but its branch is deleted if the pull request had all of it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::clean::{branch_commit, delete_branch, has_worktree, remove_worktree, worktrees_on};
use super::protocol::Ended;
use crate::Error;
use crate::commit::commit;
use crate::config::LoadedConfig;
use crate::event::{PullRequest, StateChanged, WorktreeCreated};
use crate::git::{STATUS, listed, untracked_path};
use crate::lock::ProjectLock;
use crate::prepared;
use crate::retry::Found;
use crate::store::EventStore;
use crate::task::history::{History, Readiness};
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::TaskGit;
use crate::transition::Trigger;

/// What dropping did to the worktree of a task. Dropping always keeps the branch.
///
/// Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropOutcome {
    /// The task was waiting or queued and had never run, so nothing existed in git.
    Cancelled,
    /// The worktree was removed.
    WorktreeRemoved {
        /// The commit on the branch that now holds what was not committed, if
        /// there was anything.
        saved: Option<String>,
    },
    /// The task had no worktree.
    NoWorktree,
}

impl DropOutcome {
    /// The reason of the change to Dropped: the `note` of the user, or else that
    /// they dropped it, and where the changes are that were not committed.
    fn reason(&self, note: Option<String>) -> String {
        let note = note.unwrap_or_else(|| "dropped by the user".to_owned());
        with_details(note, self.saved())
    }

    /// Says which commit holds what was not committed, if there was anything.
    fn saved(&self) -> Option<String> {
        match self {
            Self::WorktreeRemoved {
                saved: Some(commit),
            } => {
                let commit = short(commit);
                Some(format!("uncommitted changes are in commit {commit}"))
            }
            _ => None,
        }
    }
}

/// `reason` with the `details` after it, if there are any.
fn with_details(reason: String, details: impl IntoIterator<Item = String>) -> String {
    let details: Vec<String> = details.into_iter().collect();
    if details.is_empty() {
        return reason;
    }
    format!("{reason} ({})", details.join("; "))
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// Where the task that is dropped lives.
#[derive(Debug)]
pub(crate) struct Place<'a> {
    /// The lock file of the project.
    pub(crate) lock: &'a Path,
    /// Any path inside the repository.
    pub(crate) repo: &'a Path,
    /// The index for [`TaskGit`].
    pub(crate) index: PathBuf,
    /// The configuration as it is now.
    pub(crate) loaded: &'a LoadedConfig,
    /// The branch that a task starts from now.
    pub(crate) base: &'a str,
}

/// Drops the task `id`: commits what is left in its worktree to its branch,
/// removes the worktree, and records `note`. The branch and the logs stay.
///
/// Ignored files are not committed and go with the worktree. The copies and links
/// that nook put there are not committed either. If one of them holds something
/// else now, the task is not dropped, because nothing would have that any more.
///
/// The caller makes sure that no run of the task goes on, and that it does not start
/// meanwhile.
///
/// # Errors
///
/// Fails if the state of the task does not allow it, if a file that nook copied into the
/// worktree was edited, as [`History::find_worktree`] does, if the changes cannot be
/// committed, and if git cannot remove the worktree.
pub(crate) fn drop_task(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    note: Option<String>,
) -> Result<Ended<DropOutcome>, Error> {
    // Held until the new state is recorded, as in `clean`, because the branch may
    // move.
    let _lock = ProjectLock::acquire(place.lock)?;
    let task = store.task(id)?;
    StateChanged::new(task.state, Trigger::Drop, "checking".to_owned()).map_err(|_| {
        Error::other(format!(
            "task {id} is {}; only a task that is waiting or queued, needs review, passed, \
             failed, or ended in an error can be dropped",
            task.state
        ))
    })?;
    let history = store.history(id)?;
    let outcome = if task.never_ran() {
        DropOutcome::Cancelled
    } else {
        close_worktree(store, place, &task, &history)?
    };
    let change = StateChanged::new(task.state, Trigger::Drop, outcome.reason(note))?;
    let task = store.change_state(id, change)?;
    Ok(Ended::new(task, outcome))
}

/// Removes the worktree that a retry made for the dropped task `id`, before the task goes
/// back to `stop`, the change that dropped it. As in [`drop_task`], the branch stays and
/// gets what is not committed, such as what the setup of the worktree left. Returns `stop`,
/// whose reason then also says which commit has that.
///
/// The caller is the run of the task, whose processes have all ended.
///
/// # Errors
///
/// Fails as [`drop_task`] does, except for the state of the task.
pub(crate) fn drop_again(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    stop: StateChanged,
) -> Result<StateChanged, Error> {
    let _lock = ProjectLock::acquire(place.lock)?;
    let (task, history) = (store.task(id)?, store.history(id)?);
    let outcome = close_worktree(store, place, &task, &history)?;
    Ok(StateChanged {
        reason: with_details(stop.reason, outcome.saved()),
        ..stop
    })
}

/// Closes the task `id`, whose pull request `pull_request` was merged on GitHub, as
/// [`drop_task`] gives one up: the worktree is removed, and the logs stay. The local branch
/// is deleted if it points to `merged`, the last commit of the pull request when it was
/// merged, as GitHub says. Otherwise it stays, and the reason of the task says why. The
/// local base branch does not matter, because it usually lacks the merge.
///
/// Returns `None` and changes nothing if the user has to decide: the task still runs, or
/// has something else than the commit that Nook pushed last.
///
/// The caller makes sure that no run of the task goes on, and that it does not start
/// meanwhile.
///
/// # Errors
///
/// Fails as [`drop_task`] does, except for the state of the task.
pub(crate) fn close_merged(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    pull_request: &PullRequest,
    merged: &str,
) -> Result<Option<Task>, Error> {
    // Held until the new state is recorded, so that whoever compares the refs never sees the
    // branch gone and the task still open.
    let _lock = ProjectLock::acquire(place.lock)?;
    let task = store.task(id)?;
    let is_current = task.pull_request.as_ref() == Some(pull_request);
    if !is_current || task.commit.as_ref() != Some(&pull_request.commit) {
        return Ok(None);
    }
    let reason = merged_reason(pull_request);
    if StateChanged::new(task.state, Trigger::Merge, reason.clone()).is_err() {
        return Ok(None);
    }
    let history = store.history(id)?;
    let outcome = close_worktree(store, place, &task, &history)?;
    let kept = delete_merged_branch(place.repo, &task.branch, merged)?;
    let reason = with_details(reason, outcome.saved().into_iter().chain(kept));
    let change = StateChanged::new(task.state, Trigger::Merge, reason)?;
    store.change_state(id, change).map(Some)
}

/// The reason of a task that was closed because `pull_request` was merged, without details.
fn merged_reason(pull_request: &PullRequest) -> String {
    format!("PR #{}", pull_request.number)
}

/// Whether Nook deleted the branch of `task` when it closed the task as merged. If not, the
/// reason of the task has the detail from [`delete_merged_branch`].
///
/// A version of Nook that kept every branch gave no detail, so this is only for a task that
/// this daemon has closed.
pub(crate) fn was_branch_deleted(task: &Task) -> bool {
    let pull_request = task.pull_request.as_ref();
    task.state == TaskState::Merged
        && pull_request.is_some_and(|pull_request| task.reason == merged_reason(pull_request))
}

/// Deletes the local branch `branch` of a task whose worktree was removed, if it points to
/// `merged` and no other worktree has it checked out. Returns `None` if it did, and
/// otherwise why not. The caller holds the [`ProjectLock`].
fn delete_merged_branch(repo: &Path, branch: &str, merged: &str) -> Result<Option<String>, Error> {
    let Some(commit) = branch_commit(repo, branch)? else {
        return Ok(Some("the branch was gone already".to_owned()));
    };
    let why = if commit != merged {
        format!(
            "its last commit {} is not {}, with which the pull request was merged",
            short(&commit),
            short(merged)
        )
    } else if let Some(worktree) = worktrees_on(repo, branch)?.first() {
        let worktree = listed(&[worktree.to_string_lossy()]);
        format!("it is checked out in {worktree}")
    } else if let Err(error) = delete_branch(repo, branch, merged) {
        // For example because it moved just now. Git explains some failures in a paragraph.
        let error = error.to_string();
        error.lines().next().unwrap_or_default().to_owned()
    } else {
        return Ok(None);
    };
    Ok(Some(format!("kept the branch because {why}")))
}

/// The caller holds the [`ProjectLock`].
fn close_worktree(
    store: &mut EventStore,
    place: &Place<'_>,
    task: &Task,
    history: &History,
) -> Result<DropOutcome, Error> {
    let is_listed = has_worktree(place.repo, task)?;
    if !task.worktree.exists() {
        if !is_listed {
            return Ok(DropOutcome::NoWorktree);
        }
        remove_worktree(place.repo, &task.worktree, &[])?;
        return Ok(DropOutcome::WorktreeRemoved { saved: None });
    }
    if history.readiness == Readiness::Removed && !is_listed {
        // What is there now is not of this task.
        return Ok(DropOutcome::NoWorktree);
    }
    let Found::Worktree { base_commit } =
        history.find_worktree(place.repo, task, place.index.clone(), place.base)?
    else {
        return Ok(DropOutcome::NoWorktree);
    };
    let git = TaskGit::open(&task.worktree, place.index.clone())?;
    let settings = history.settings(place.loaded).config.worktree;
    let prepared: Vec<PathBuf> = prepared::paths(&settings).collect();
    let unchanged = untouched_copies(&git, task, history, &prepared)?;
    let merged = history.bases.merged(&git, &base_commit)?;
    let recorded = commit(&git, task, &merged, &prepared)?;
    remove_worktree(place.repo, &task.worktree, &unchanged)?;
    if history.base_commit.is_none() {
        // A task from before this was recorded. A later run needs it.
        let created = WorktreeCreated {
            base_commit,
            contains: Vec::new(),
            from_github: None,
        };
        store.record_worktree_created(task.id, created)?;
    }
    Ok(DropOutcome::WorktreeRemoved {
        saved: recorded.created.then_some(recorded.commit),
    })
}

/// The untracked files and links at the `prepared` paths, which are not committed.
/// Fails if one of them is not what nook put there.
fn untouched_copies(
    git: &TaskGit,
    task: &Task,
    history: &History,
    prepared: &[PathBuf],
) -> Result<Vec<PathBuf>, Error> {
    let unchanged = history
        .placed
        .as_ref()
        .map_or_default(|placed| prepared::unchanged(placed, &task.worktree));
    // Compared with the commit, not with what the agent left in the index.
    git.read("HEAD")?;
    let status = git.git(STATUS).entries()?;
    let (ours, edited): (Vec<PathBuf>, Vec<PathBuf>) = status
        .iter()
        .filter_map(|entry| untracked_path(entry))
        .filter(|path| prepared.iter().any(|entry| path.starts_with(entry)))
        .map(Path::to_path_buf)
        .partition(|path| unchanged.contains(path));
    if edited.is_empty() {
        return Ok(ours);
    }
    let edited: Vec<_> = edited.iter().map(|path| path.to_string_lossy()).collect();
    Err(Error::other(format!(
        "the worktree {} was not removed, because files that Nook copied into it were edited, and \
         Nook does not commit those; copy what you need and delete them:\n{}",
        task.worktree.display(),
        listed(&edited)
    )))
}
