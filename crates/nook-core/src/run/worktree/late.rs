//! What changed in a worktree after everything in it was committed, such as during its teardown,
//! which can take minutes.
//!
//! nook cannot tell what a person or an agent did then from what the teardown did, so it keeps all
//! of it, and asks nobody. The commit is not on the branch of the task: a retry would start from
//! what a teardown has left of the files, and a person may push or merge the branch. It is below
//! [`KEPT`], which Git does not push by itself, and where nook deletes nothing.
//!
//! The commit has everything that Git does not ignore, and did not ignore before. So unlike a commit
//! of a task, it has a file that nook copied into the worktree, if somebody changed that since.

use std::path::Path;
use std::sync::Arc;

use nook_protocol::event::{ChangesKept, Event};

use super::away;
use super::clean::{Found, cannot_be_read};
use super::commits::is_only_at;
use super::drop_task::short;
use super::making::FILES_LIMIT;
use super::rest::Keeper;
use super::unsaved::check_nothing_only_staged;
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::prepared::{self, made::LeftOut};
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::ignored::Ignored;
use crate::system::files::is_gone;

const KEPT: &str = "refs/nook/kept";

/// What is known about the worktree from before something could change it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Before<'a> {
    pub(super) history: &'a Arc<History>,
    pub(super) ignored: &'a Arc<Ignored>,
}

/// Returns what it kept and recorded, if anything changed. `git` is that of a worktree in which
/// everything was committed `before`, apart from what nook and the setup put there. What is still
/// as in `earlier` is not kept twice.
///
/// Fails if a commit cannot have all of it. Then the worktree has to stay.
///
/// The [`ProjectLock`](crate::system::lock::ProjectLock) is held all the time. Without it, a retry
/// could begin in the worktree, and the last look would have to wait for the lock afterwards, while
/// nobody sees what changes.
pub(super) fn keep(
    store: &mut EventStore,
    id: TaskId,
    git: &Arc<TaskGit>,
    before: Before<'_>,
    keeper: Keeper<'_>,
    earlier: Option<&ChangesKept>,
) -> Result<Option<ChangesKept>, Error> {
    let what = format!("keep what changed in {}", git.worktree().display());
    let commit = {
        let (git, earlier) = (Arc::clone(git), earlier.cloned());
        let (history, ignored) = (Arc::clone(before.history), Arc::clone(before.ignored));
        move || commit_of_changes(&git, id, &history, &ignored, earlier.as_ref())
    };
    let Some(commit) = keeper.finish_git(store, FILES_LIMIT, &what, commit)? else {
        return Ok(None);
    };
    // Each one has its own name, because a task can be closed, run again, and be closed again.
    let reference = format!("{KEPT}/{id}/{}", short(&commit));
    git.git(["update-ref", &reference, &commit]).run()?;
    let kept = ChangesKept { commit, reference };
    store.record(id, Event::ChangesKept(kept.clone()))?;
    tracing::info!(task = %id, commit = kept.commit, "kept what changed in the worktree");
    Ok(Some(kept))
}

/// Also a commit that somebody made without a branch, and that is still checked out.
fn commit_of_changes(
    git: &TaskGit,
    id: TaskId,
    history: &History,
    ignored: &Ignored,
    earlier: Option<&ChangesKept>,
) -> Result<Option<String>, Error> {
    let placed = history.placed.as_ref();
    let unchanged = placed.map_or_default(|it| prepared::unchanged(it, git.worktree()));
    let mut found = Found::besides(git, &unchanged, ignored)?;
    found.leave_out(ignored);
    let head = git.head()?;
    let only_there = |commit: String| {
        let is_only_there = is_only_at(&commit, git.common_dir())?;
        Ok(is_only_there.then_some(commit))
    };
    if found.changes.is_empty() {
        return only_there(head);
    }
    let why = git.why_not_committed(&found.changes);
    if !why.is_empty() || { found.in_submodules() }.any(|it| !found.is_submodule(it)) {
        return Err(Error::refused(found.not_removed(git, &why)));
    }
    let left_out = LeftOut::unchanged(placed, git.worktree(), ignored.clone());
    let expected = history.expected();
    check_nothing_only_staged(git, &expected, &left_out, &unchanged)?;
    git.read_to_replace(&expected)?;
    git.add_changes(&left_out)?;
    git.refuse_new_repositories("HEAD")?;
    let tree = git.git(["write-tree"]).text()?;
    let has_it = |commit: &str| {
        let of_commit = git.git(["rev-parse", &format!("{commit}^{{tree}}")]);
        Ok::<_, Error>(of_commit.text()? == tree)
    };
    // Such as after `git rm --cached`.
    if has_it(&head)? {
        return only_there(head);
    }
    if let Some(earlier) = earlier
        && has_it(&earlier.commit)?
    {
        return Ok(None);
    }
    let message = format!("What changed while nook closed task {id}\n\nNook-Task: {id}");
    let commit = ["commit-tree", "-p", &head, "-m", &message, tree.trim()];
    Ok(Some(git.git(commit).text()?.trim().to_owned()))
}

/// Removes the worktree by force, and [keeps](keep) what changed in it since the last look, which
/// kept `earlier`. Returns what could not be deleted, see [`away::remove`], and what it kept.
///
/// This look is as close to the removal as it can be. nook does not look again once the files were
/// moved: whatever takes time then is time in which nook can be killed, or a program can make the
/// directory again.
pub(super) fn remove(
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    git: &Arc<TaskGit>,
    before: Before<'_>,
    keeper: Keeper<'_>,
    earlier: Option<&ChangesKept>,
) -> Result<(Option<String>, Option<ChangesKept>), Error> {
    let worktree = &task.worktree;
    // The teardown can have deleted it.
    let kept = if is_gone(worktree).map_err(|why| cannot_be_read(worktree, &why))? {
        None
    } else {
        keep(store, task.id, git, before, keeper, earlier)?
    };
    let left = away::remove(repo, worktree, keeper, &["--force"])?;
    Ok((left, kept))
}

#[cfg(test)]
mod tests;
