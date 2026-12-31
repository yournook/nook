//! What a daemon leaves that is killed after it made the worktree of a task and before it
//! recorded that.
//!
//! Which changes the branch has of the tasks that this one needs cannot be told from Git later:
//! they can have another commit by then, or be merged, and the base branch goes on. So Nook
//! records [where the task starts](Event::StartFound) before it makes the branch, and whatever
//! uses the worktree next completes the record from that.

use std::path::Path;

use nook_protocol::event::BuiltOn;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::Task;
use crate::records::task::history::History;
use crate::repository::branch::resolve_branch;
use crate::run::earlier::taken::newest;
use crate::run::recovery::ensure_over;
use crate::run::worktree::making::{self, Making};
use crate::run::worktree::rest::Keeper;
use crate::run::worktree::{self, has_worktree};
use crate::system::lock::ProjectLock;

#[cfg(doc)]
use nook_protocol::event::Event;

/// Creates the branch and the worktree of `task` at the start of `built_on`, and records that so
/// that [`complete`] can go on if the daemon is killed meanwhile.
///
/// # Errors
///
/// Fails as [`worktree::create`] and [`Making::make`] do, except for the base, and if SQLite fails.
pub(crate) fn create(
    store: &mut EventStore,
    making: &Making<'_>,
    built_on: BuiltOn,
) -> Result<(), Error> {
    let Making {
        lock, repo, task, ..
    } = *making;
    let locks = ProjectLock::acquire_to_create(lock)?;
    delete_unused_branch(store, repo, task)?;
    // Before the record, or else a worktree of somebody else would count as made by Nook.
    worktree::ensure_none(repo, task)?;
    store.record_start_found(task.id, built_on.clone())?;
    making.make(store, locks, &built_on.start, true)?;
    store.record_worktree_at(task.id, built_on)
}

/// Deletes the branch of `task` if an earlier run got no further than that, or else no later one
/// could start. Git makes the branch first, and leaves it if there is no room for the worktree.
/// It is only that branch if it is exactly where Nook was about to make it, so nothing is lost.
fn delete_unused_branch(store: &EventStore, repo: &Path, task: &Task) -> Result<(), Error> {
    let starts = store.history(task.id)?.starts;
    let Some(commit) = worktree::branch_commit(repo, &task.branch)? else {
        return Ok(());
    };
    let is_unused = starts.iter().any(|built_on| built_on.start == commit)
        && worktree::worktrees_on(repo, &task.branch)?.is_empty();
    if is_unused {
        worktree::delete_branch(repo, &task.branch, &commit)?;
    }
    Ok(())
}

/// The history of `task`, in which its worktree is recorded if Nook made one. The caller holds
/// the [`ProjectLock`].
///
/// Several starts can be recorded, because a `git` that goes on after its daemon was killed can
/// make the branch when a later run has found another start. The [`newest`] one that the branch
/// has counts, and not the last one, which can be an older commit. If it has none, Nook did not
/// make the worktree, and nothing is recorded.
///
/// With a `keeper`, a worktree whose Git was cut off before all files were there is removed.
///
/// # Errors
///
/// Fails if git or SQLite fails, and if Git has not finished making the worktree.
pub(crate) fn complete(
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    keeper: Option<Keeper<'_>>,
) -> Result<History, Error> {
    let history = store.history(task.id)?;
    if history.has_recorded_worktree() || !has_worktree(repo, task)? {
        return Ok(history);
    }
    // It was made again after the task was dropped.
    if history.base_commit.is_some() {
        ensure_finished(repo, task, &history, keeper)?;
        return Ok(history);
    }
    let head = resolve_branch(repo, &task.branch)?;
    let starts = { history.starts.iter() }.map(|built_on| built_on.start.as_str());
    let Some(made_at) = newest(repo, &starts.collect::<Vec<_>>(), &[&head])? else {
        return Ok(history);
    };
    if !ensure_finished(repo, task, &history, keeper)? {
        return Ok(history);
    }
    store.record_worktree_at(task.id, history.starts[made_at].clone())?;
    store.history(task.id)
}

/// Fails if Git still makes the worktree of `task`, which it locks meanwhile, or was cut off, for
/// example because the computer lost power. The files that are not there yet would look as if the
/// agent had deleted them.
///
/// Returns `false` if it was cut off and is removed now. Git writes the index after the files, so
/// without one, nobody can have used the worktree. Otherwise Nook does not remove it, and neither if a
/// `git` can still write in it.
fn ensure_finished(
    repo: &Path,
    task: &Task,
    history: &History,
    keeper: Option<Keeper<'_>>,
) -> Result<bool, Error> {
    if !worktree::is_locked(repo, &task.worktree)? {
        return Ok(true);
    }
    if let Some(keeper) = keeper
        && matches!(worktree::has_index(&task.worktree), Ok(false))
        && ensure_over(task, history.process_group.clone()).is_ok()
    {
        making::undo(repo, task, keeper)?;
        return Ok(false);
    }
    let worktree = task.worktree.display();
    Err(Error::other(format!(
        "Git has not finished making the worktree {worktree}; try again in a moment, or if no git \
         works there any more, remove it with git worktree remove --force --force {worktree}"
    )))
}

#[cfg(test)]
mod tests;
