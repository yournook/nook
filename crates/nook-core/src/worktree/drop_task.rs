//! Giving up a task: removing its worktree and keeping its branch, with
//! everything that was not committed yet.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::clean::{has_worktree, remove_worktree};
use crate::Error;
use crate::commit::commit;
use crate::config::LoadedConfig;
use crate::event::{PullRequest, StateChanged, WorktreeCreated};
use crate::git::untracked_path;
use crate::lock::ProjectLock;
use crate::prepared;
use crate::retry::{Found, History, Readiness};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::TaskGit;
use crate::transition::Trigger;

/// What dropping did to a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The task after it became Dropped.
    pub task: Task,
    /// What happened to its worktree.
    pub outcome: DropOutcome,
}

/// What dropping did to the worktree of a task. The branch is always kept.
///
/// Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropOutcome {
    /// The task was queued and had never run, so nothing existed in git.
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
        match self {
            Self::WorktreeRemoved {
                saved: Some(commit),
            } => format!("{note} ({})", Saved(commit)),
            _ => note,
        }
    }
}

/// Says which commit holds what was not committed.
struct Saved<'a>(&'a str);

impl fmt::Display for Saved<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let short = self.0.get(..12).unwrap_or(self.0);
        write!(f, "uncommitted changes are in commit {short}")
    }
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
/// Returns [`Error::NotDroppable`] if the state of the task does not allow it,
/// [`Error::CopiesEdited`], the errors of [`History::find_worktree`] and of
/// committing, and [`Error::Git`] if the worktree cannot be removed.
pub(crate) fn drop_task(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    note: Option<String>,
) -> Result<Dropped, Error> {
    // Held until the new state is recorded, as in `clean`, because the branch may
    // move.
    let _lock = ProjectLock::acquire(place.lock)?;
    let task = store.task(id)?;
    StateChanged::new(task.state, Trigger::Drop, "checking".to_owned()).map_err(|_| {
        Error::NotDroppable {
            id,
            state: task.state,
        }
    })?;
    let history = History::read(&store.events(id)?);
    let outcome = if task.state == TaskState::Queued && history.run == 1 {
        DropOutcome::Cancelled
    } else {
        close_worktree(store, place, &task, &history)?
    };
    let change = StateChanged::new(task.state, Trigger::Drop, outcome.reason(note))?;
    let task = store.change_state(id, change)?;
    Ok(Dropped { task, outcome })
}

/// Closes the task `id`, whose pull request `pull_request` was merged on GitHub, as
/// [`drop_task`] gives one up: the worktree is removed, and the branch and the logs stay.
/// Returns `None` and changes nothing if the user has to decide: the task still runs, or
/// has something else than the commit that Nook pushed last.
///
/// The caller makes sure that no run of the task goes on, and that it does not start
/// meanwhile.
///
/// # Errors
///
/// Returns the errors of [`drop_task`], except for [`Error::NotDroppable`].
pub(crate) fn close_merged(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    pull_request: &PullRequest,
) -> Result<Option<Task>, Error> {
    let _lock = ProjectLock::acquire(place.lock)?;
    let task = store.task(id)?;
    let is_current = task.pull_request.as_ref() == Some(pull_request);
    if !is_current || task.commit.as_ref() != Some(&pull_request.commit) {
        return Ok(None);
    }
    let reason = format!("PR #{}", pull_request.number);
    if StateChanged::new(task.state, Trigger::Merge, reason.clone()).is_err() {
        return Ok(None);
    }
    let history = History::read(&store.events(id)?);
    let outcome = close_worktree(store, place, &task, &history)?;
    let reason = outcome.reason(Some(reason));
    let change = StateChanged::new(task.state, Trigger::Merge, reason)?;
    store.change_state(id, change).map(Some)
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
        remove_worktree(place.repo, &task.worktree, Vec::new())?;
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
    let recorded = commit(&git, task, history.run, &merged, &prepared)?;
    remove_worktree(place.repo, &task.worktree, unchanged)?;
    if history.base_commit.is_none() {
        // A task from before this was recorded. A later run needs it.
        store.record_worktree_created(task.id, WorktreeCreated { base_commit })?;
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
    let status = git.run(&[
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ])?;
    let (ours, edited): (Vec<PathBuf>, Vec<PathBuf>) = status
        .split_terminator('\0')
        .filter_map(untracked_path)
        .filter(|path| prepared.iter().any(|entry| path.starts_with(entry)))
        .map(Path::to_path_buf)
        .partition(|path| unchanged.contains(path));
    if edited.is_empty() {
        return Ok(ours);
    }
    Err(Error::CopiesEdited {
        path: task.worktree.clone(),
        // A path may contain control characters, even a newline.
        changes: edited
            .iter()
            .map(|path| path.to_string_lossy().replace(char::is_control, "?"))
            .collect::<Vec<_>>()
            .join("\n"),
    })
}
