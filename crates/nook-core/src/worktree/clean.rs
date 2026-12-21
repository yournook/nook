//! Ending a task: removing its worktree, and its branch if that is merged.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use super::PrepareError;
use super::WorktreeError;
use crate::Error;
use crate::branch::{BranchError, resolve_branch};
use crate::event::{Event, StateChanged, WorktreePrepared, current_run};
use crate::git::{failure, git, run, run_git, untracked_path};
use crate::lock::ProjectLock;
use crate::prepared::{self, SetAside};
use crate::store::EventStore;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// What [`clean`] did to a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleaned {
    /// The task after it became Cleaned.
    pub task: Task,
    /// What happened to its worktree and branch.
    pub outcome: Outcome,
}

/// What [`clean`] did to the worktree and branch of a task.
///
/// Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The task was queued and had never run, so it was cancelled. Nothing existed
    /// in git.
    Cancelled,
    /// The worktree was removed, and so was the branch, which was merged.
    BranchDeleted,
    /// The branch was kept, with the reason.
    BranchKept(KeptBecause),
    /// The task has no worktree and no branch to remove.
    NothingFound,
}

/// Why [`clean`] kept a branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptBecause {
    /// The branch has commits that are not in the local branch `base`. The
    /// worktree was removed.
    Unmerged { base: String },
    /// No worktree of the task was found, so nothing was removed and the
    /// branch may not be the task's own.
    WorktreeNotFound,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled while queued"),
            Self::BranchDeleted => {
                f.write_str("removed the worktree and deleted the merged branch")
            }
            Self::BranchKept(KeptBecause::Unmerged { base }) => write!(
                f,
                "removed the worktree and kept the branch because it has commits not merged into {base}"
            ),
            Self::BranchKept(KeptBecause::WorktreeNotFound) => {
                f.write_str("kept the branch because the task's worktree was not found")
            }
            Self::NothingFound => f.write_str("found no worktree or branch to remove"),
        }
    }
}

/// Cleans `task`: cancels it if it is queued, otherwise removes its worktree
/// and, if the branch is merged into the local branch `base`, deletes the
/// branch.
///
/// A task that is queued for its first run has nothing in git, so only its state
/// changes. One that is queued for a retry is treated like one that has ended. The
/// caller makes sure that it does not start meanwhile. For these, the worktree is the entry of `git worktree list`
/// that has both the task's branch and the task's stored path; the name of the
/// directory is never used. A worktree with uncommitted changes, untracked
/// files included, is not removed. The untracked copies and links that
/// [`prepare`](super::prepare()) recorded are no such change while they are as recorded, and they
/// are removed with the worktree; a link is removed itself, never the directory
/// it points to. A copy that was edited since is a change. The branch is
/// deleted only by its exact name and only if it still points to the commit
/// that was checked as merged; otherwise it is kept, and so is a branch whose
/// worktree was not found, because it may not be the task's own. Nothing is
/// forced, and nothing is changed until every check has passed. The logs of the
/// task are kept.
///
/// `repo` is any path inside the repository, and `lock` the lock file of the
/// project, from [`NookDir::project_lock`](crate::paths::NookDir::project_lock).
/// Removing the worktree and the branch holds the [`ProjectLock`], so it waits
/// for another operation that changes the repository's metadata. Cancelling a
/// task that has never run does not take it.
///
/// # Errors
///
/// Returns [`Error::ProjectLock`] if the project lock cannot be taken,
/// [`TaskError::TaskNotFound`] if there is no such task,
/// [`WorktreeError::NotCleanable`] if the task is Preparing, Running, Verifying,
/// or already Cleaned, [`WorktreeError::WorktreeDirty`] if the worktree has
/// uncommitted changes, [`PrepareError::RemovePrepared`] if a prepared file cannot be
/// removed, [`BranchError::BranchNotFound`] if `base` is not a local branch, and
/// [`Error::Git`] if git cannot be run or a git command fails. It also returns
/// the errors of [`EventStore::change_state`].
pub fn clean(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    id: TaskId,
    base: &str,
) -> Result<Cleaned, Error> {
    let (mut task, mut trigger) = cleanable(store, id)?;

    let _lock;
    let has_run = current_run(&store.events(id)?) > 1;
    let outcome = if task.state == TaskState::Queued && !has_run {
        Outcome::Cancelled
    } else {
        // Held until the new state is recorded, so that whoever compares the
        // refs under the lock never sees the branch gone and the task not yet
        // Cleaned. Listing the worktrees needs it too: that fails while another
        // operation has half written `.git/worktrees`, just as removing does.
        _lock = ProjectLock::acquire(lock)?;
        // A decision or another clean may have changed the task while this
        // waited, and the new state must not be recorded from an old one.
        (task, trigger) = cleanable(store, id)?;
        let prepared = last_prepared(store, id)?;
        remove_worktree_and_branch(repo, &task, base, prepared.as_ref())?
    };
    let change = StateChanged::new(task.state, trigger, outcome.to_string())?;
    let task = store.change_state(id, change)?;
    Ok(Cleaned { task, outcome })
}

/// Reads task `id` and the trigger that cleans it, or fails if its state cannot
/// be cleaned.
fn cleanable(store: &EventStore, id: TaskId) -> Result<(Task, Trigger), Error> {
    let task = store.task(id)?;
    let trigger = if task.state == TaskState::Queued {
        Trigger::Cancel
    } else {
        Trigger::Clean
    };
    StateChanged::new(task.state, trigger, "checking".to_owned()).map_err(|_| {
        WorktreeError::NotCleanable {
            id,
            state: task.state,
        }
    })?;
    Ok((task, trigger))
}

/// The caller holds the [`ProjectLock`].
fn remove_worktree_and_branch(
    repo: &Path,
    task: &Task,
    base: &str,
    prepared: Option<&WorktreePrepared>,
) -> Result<Outcome, Error> {
    let branch_commit = branch_commit(repo, &task.branch)?;
    if !has_worktree(repo, task)? {
        return Ok(if branch_commit.is_some() {
            Outcome::BranchKept(KeptBecause::WorktreeNotFound)
        } else {
            Outcome::NothingFound
        });
    }
    let untracked_prepared = if task.worktree.exists() {
        check_no_changes(&task.worktree, prepared)?
    } else {
        Vec::new()
    };
    let base_commit = resolve_branch(repo, base)?;
    let branch_commit = branch_commit.ok_or_else(|| BranchError::BranchNotFound {
        branch: task.branch.clone(),
    })?;
    let merged = git(
        repo,
        &["merge-base", "--is-ancestor", &branch_commit, &base_commit],
    )?
    .is_some();

    remove_worktree(repo, &task.worktree, untracked_prepared)?;
    if !merged {
        return Ok(Outcome::BranchKept(KeptBecause::Unmerged {
            base: base.to_owned(),
        }));
    }
    delete_branch(repo, &task.branch, &branch_commit)?;
    Ok(Outcome::BranchDeleted)
}

/// Deletes the local branch `branch` if it still points to `commit`. Git compares and
/// deletes in one step, so a commit made in between is not lost. If the branch is an alias
/// of another one, only the alias is deleted.
pub(super) fn delete_branch(repo: &Path, branch: &str, commit: &str) -> Result<(), Error> {
    let name = format!("refs/heads/{branch}");
    run_git(repo, &["update-ref", "--no-deref", "-d", &name, commit]).map(drop)
}

/// Removes `worktree`, with the files and links at `untracked_prepared` in it. Git
/// refuses if anything else is not committed, and then nothing changes. The caller
/// holds the [`ProjectLock`].
pub(super) fn remove_worktree(
    repo: &Path,
    worktree: &Path,
    untracked_prepared: Vec<PathBuf>,
) -> Result<(), Error> {
    let name = worktree.to_str().ok_or_else(|| Error::NonUtf8Path {
        path: worktree.to_path_buf(),
    })?;
    let aside = SetAside::new(worktree, untracked_prepared)?;
    if let Err(error) = run_git(repo, &["worktree", "remove", name]) {
        aside.restore();
        return Err(error);
    }
    aside.delete();
    Ok(())
}

/// Fails if `worktree` has uncommitted changes other than untracked paths of
/// `prepared` that are still as they were recorded, and returns those paths.
fn check_no_changes(
    worktree: &Path,
    prepared: Option<&WorktreePrepared>,
) -> Result<Vec<PathBuf>, Error> {
    let unchanged: HashSet<PathBuf> = prepared
        .into_iter()
        .flat_map(|prepared| prepared::unchanged(prepared, worktree))
        .collect();
    // Every untracked file by itself, not only the directory it is in. With
    // `--no-renames`, every record is a status and one path.
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=all",
        "--no-renames",
    ];
    let status = run_git(worktree, &args)?;
    let (ours, changes): (Vec<&str>, Vec<&str>) = status
        .split_terminator('\0')
        .partition(|record| untracked_path(record).is_some_and(|path| unchanged.contains(path)));
    if changes.is_empty() {
        Ok(ours
            .into_iter()
            .filter_map(untracked_path)
            .map(Path::to_path_buf)
            .collect())
    } else {
        Err(WorktreeError::WorktreeDirty {
            path: worktree.to_path_buf(),
            // A path may contain control characters, even a newline.
            changes: changes
                .iter()
                .map(|record| record.replace(char::is_control, "?"))
                .collect::<Vec<_>>()
                .join("\n"),
        }
        .into())
    }
}

/// The last record of what [`prepare`](super::prepare()) put in the worktree of the task.
fn last_prepared(store: &EventStore, id: TaskId) -> Result<Option<WorktreePrepared>, Error> {
    let events = store.events(id)?;
    Ok(events
        .into_iter()
        .rev()
        .find_map(|recorded| match recorded.event {
            Event::WorktreePrepared(prepared) => Some(prepared),
            _ => None,
        }))
}

/// The commit of the local branch `branch`, or `None` if it does not exist.
pub(super) fn branch_commit(repo: &Path, branch: &str) -> Result<Option<String>, Error> {
    match resolve_branch(repo, branch) {
        Ok(commit) => Ok(Some(commit)),
        Err(Error::Branch(BranchError::BranchNotFound { .. })) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `git worktree list` has an entry with the task's branch and the
/// task's stored worktree path.
pub(crate) fn has_worktree(repo: &Path, task: &Task) -> Result<bool, Error> {
    Ok(worktrees_on(repo, &task.branch)?.contains(&canonical(&task.worktree)))
}

/// The worktrees in `git worktree list` that have the local branch `branch` checked out.
pub(super) fn worktrees_on(repo: &Path, branch: &str) -> Result<Vec<PathBuf>, Error> {
    let args = ["worktree", "list", "--porcelain", "-z"];
    let output = run(repo, &args)?;
    if !output.status.success() {
        return Err(failure(&args, &output.stderr));
    }
    let expected_branch = format!("refs/heads/{branch}");
    let mut found = Vec::new();
    // In each entry, the `worktree` field comes before the `branch` field.
    let mut listed: Option<PathBuf> = None;
    for field in output.stdout.split(|&byte| byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            listed = Some(canonical(Path::new(OsStr::from_bytes(path))));
        } else if field.strip_prefix(b"branch ") == Some(expected_branch.as_bytes()) {
            found.extend(listed.take());
        }
    }
    Ok(found)
}

/// The canonical form of `path`, which git prints for worktrees. If `path` no
/// longer exists, its parent is canonicalized instead.
fn canonical(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|error| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => parent.canonicalize().map(|parent| parent.join(name)),
            _ => Err(error),
        })
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::{branch_commit, delete_branch};
    use crate::Error;

    #[test]
    fn a_branch_that_moved_after_it_was_compared_is_not_deleted() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let compared = repo.write("file", "one").commit("one");
        repo.git(&["switch", "-q", "-c", "task"]);
        let moved = repo.write("file", "two").commit("two");
        repo.git(&["switch", "-q", "main"]);

        let deleted = delete_branch(repo.path(), "task", &compared);

        assert!(matches!(deleted, Err(Error::Git { .. })), "{deleted:?}");
        let commit = branch_commit(repo.path(), "task").unwrap();
        assert_eq!(commit, Some(moved.clone()));
        delete_branch(repo.path(), "task", &moved).unwrap();
        assert_eq!(branch_commit(repo.path(), "task").unwrap(), None);
    }

    #[test]
    fn the_branch_that_an_alias_points_to_is_not_deleted() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let commit = repo.write("file", "one").commit("one");
        repo.git(&["symbolic-ref", "refs/heads/task", "refs/heads/main"]);

        delete_branch(repo.path(), "task", &commit).unwrap();

        let branches = repo.git(&["for-each-ref", "--format=%(refname)"]);
        assert_eq!(branches, "refs/heads/main");
    }
}
