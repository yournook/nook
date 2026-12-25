//! What a daemon leaves that is killed after it made the worktree of a task and before it
//! recorded that.
//!
//! Which changes the branch has of the tasks that this one needs cannot be told from Git later:
//! they can have another commit by then, or be merged, and the base branch goes on. So Nook
//! records [where the task starts](Event::StartFound) before it makes the branch, and whatever
//! uses the worktree next completes the record from that.

use std::path::Path;

use crate::Error;
use crate::branch::resolve_branch;
use crate::earlier::taken::newest;
use crate::event::BuiltOn;
#[cfg(doc)]
use crate::event::Event;
use crate::lock::ProjectLock;
use crate::store::EventStore;
use crate::task::Task;
use crate::task::history::History;
use crate::worktree::{self, has_worktree};

/// Creates the branch and the worktree of `task` at the start of `built_on`, and records that so
/// that [`complete`] can go on if the daemon is killed meanwhile. The other parameters are as for
/// [`worktree::create`].
///
/// # Errors
///
/// Fails as [`worktree::create`] does, except for the base, and if SQLite fails.
pub(crate) fn create(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    task: &Task,
    built_on: BuiltOn,
) -> Result<(), Error> {
    let _lock = ProjectLock::acquire(lock)?;
    delete_unused_branch(store, repo, task)?;
    // Before the record, or else a worktree of somebody else would count as made by Nook.
    worktree::ensure_none(repo, task)?;
    store.record_start_found(task.id, built_on.clone())?;
    worktree::create_at(repo, task, &built_on.start)?;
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
/// # Errors
///
/// Fails if git or SQLite fails, and if Git has not finished making the worktree.
pub(crate) fn complete(store: &mut EventStore, repo: &Path, task: &Task) -> Result<History, Error> {
    let history = store.history(task.id)?;
    if history.has_recorded_worktree() || !has_worktree(repo, task)? {
        return Ok(history);
    }
    if history.base_commit.is_some() {
        // It was made again after the task was dropped.
        ensure_finished(repo, task)?;
        return Ok(history);
    }
    let head = resolve_branch(repo, &task.branch)?;
    let starts = { history.starts.iter() }.map(|built_on| built_on.start.as_str());
    let Some(made_at) = newest(repo, &starts.collect::<Vec<_>>(), &[&head])? else {
        return Ok(history);
    };
    ensure_finished(repo, task)?;
    store.record_worktree_at(task.id, history.starts[made_at].clone())?;
    store.history(task.id)
}

/// Fails if Git still makes the worktree of `task`, which it locks meanwhile, or was cut off, for
/// example because the computer lost power. The files that are not there yet would look as if the
/// agent had deleted them. Nook does not remove it, because a `git` can still write in it.
fn ensure_finished(repo: &Path, task: &Task) -> Result<(), Error> {
    if !worktree::is_locked(repo, &task.worktree)? {
        return Ok(());
    }
    let worktree = task.worktree.display();
    Err(Error::other(format!(
        "Git has not finished making the worktree {worktree}; try again in a moment, or if no git \
         works there any more, remove it with git worktree remove --force --force {worktree}"
    )))
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::*;
    use crate::store::fixture::{Fixture, created};

    /// The start that is recorded for a branch at the second of three commits, after Nook was
    /// about to make it at each of `starts`: a number of a commit, or 9 for one that is gone.
    fn recorded(starts: &[usize]) -> Option<usize> {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let commits = ["one", "two", "three"].map(|name| repo.write(name, "x\n").commit(name));
        let commit = |number: &usize| match commits.get(*number) {
            Some(commit) => commit.clone(),
            None => "1".repeat(40),
        };
        let mut store = Fixture::new().open();
        let mut created = created("nook/1");
        created.worktree = home.path().join("worktree");
        let task = store.create_task(|_| created).unwrap();
        for start in starts {
            let built_on = BuiltOn {
                start: commit(start),
                of: Vec::new(),
                from_github: None,
            };
            store.record_start_found(task.id, built_on).unwrap();
        }
        assert_eq!(
            complete(&mut store, repo.path(), &task)
                .unwrap()
                .base_commit,
            None,
            "there is no worktree yet"
        );
        worktree::create_at(repo.path(), &task, &commits[1]).unwrap();

        let history = complete(&mut store, repo.path(), &task).unwrap();

        // Once it is recorded, that stays.
        let events = store.events(task.id).unwrap();
        let again = complete(&mut store, repo.path(), &task).unwrap();
        assert_eq!(again.base_commit, history.base_commit);
        if history.base_commit.is_some() {
            assert_eq!(store.events(task.id).unwrap(), events);
        }
        let base_commit = history.base_commit?;
        commits.iter().position(|commit| *commit == base_commit)
    }

    #[test]
    fn a_branch_started_at_the_newest_start_that_it_has() {
        for (starts, expected) in [
            (&[1][..], Some(1)),
            (&[0, 1], Some(1)),
            (&[1, 0], Some(1)),
            (&[0, 1, 0, 2], Some(1)),
            (&[1, 2], Some(1)),
            (&[1, 9], Some(1)),
            (&[2, 9], None),
            (&[], None),
        ] {
            assert_eq!(recorded(starts), expected, "{starts:?}");
        }
    }
}
