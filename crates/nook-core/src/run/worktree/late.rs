//! What changed in a worktree after everything in it was committed, such as during its teardown,
//! which can take minutes.
//!
//! nook cannot tell what a person or an agent did then from what the teardown did, so it keeps all
//! of it, and asks nobody. The commit is not on the branch of the task: a retry would start from
//! what a teardown has left of the files, and a person may push or merge the branch. It is below
//! [`KEPT`], which Git does not push by itself, and where nook deletes nothing.
//!
//! The commit has everything that Git does not ignore. So unlike a commit of a task, it has a file
//! that nook copied into the worktree, if somebody changed that since.

use std::path::Path;

use nook_protocol::event::{ChangesKept, Event};

use super::away;
use super::clean::Found;
use super::commits::is_only_at;
use super::drop_task::short;
use super::rest::Keeper;
use super::unsaved::check_nothing_only_staged;
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::prepared::{self, made::LeftOut};
use crate::repository::task_git::TaskGit;
use crate::system::error::describe;

const KEPT: &str = "refs/nook/kept";

/// Returns what it kept and recorded, if anything changed. `git` is that of a worktree in which
/// everything was committed before, apart from what nook and the setup put there, as `history` has
/// it. What is still as in `earlier` is not kept twice.
///
/// Fails if a commit cannot have all of it. Then the worktree has to stay.
pub(super) fn keep(
    store: &mut EventStore,
    id: TaskId,
    git: &TaskGit,
    history: &History,
    earlier: Option<&ChangesKept>,
) -> Result<Option<ChangesKept>, Error> {
    let Some(commit) = commit_of_changes(git, id, history, earlier)? else {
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
    earlier: Option<&ChangesKept>,
) -> Result<Option<String>, Error> {
    let placed = history.placed.as_ref();
    let unchanged = placed.map_or_default(|it| prepared::unchanged(it, git.worktree()));
    let found = Found::besides(git, &unchanged)?;
    let head = git.head()?;
    if found.changes.is_empty() {
        return Ok(is_only_at(&head, git.common_dir())?.then_some(head));
    }
    let why = git.why_not_committed(&found.changes);
    if !why.is_empty() || { found.in_submodules() }.any(|it| !found.is_submodule(it)) {
        return Err(Error::refused(found.not_removed(git, &why)));
    }
    let left_out = LeftOut::unchanged(placed, git.worktree());
    let expected = history.expected();
    check_nothing_only_staged(git, &expected, &left_out, &unchanged)?;
    git.read_to_replace(&expected)?;
    git.add_changes(&left_out)?;
    git.refuse_new_repositories("HEAD")?;
    let tree = git.git(["write-tree"]).text()?;
    if let Some(earlier) = earlier {
        let same = format!("{}^{{tree}}", earlier.commit);
        if git.git(["rev-parse", &same]).text()? == tree {
            return Ok(None);
        }
    }
    let message = format!("What changed while nook closed task {id}\n\nNook-Task: {id}");
    let commit = ["commit-tree", "-p", &head, "-m", &message, tree.trim()];
    Ok(Some(git.git(commit).text()?.trim().to_owned()))
}

/// Removes the worktree by force, and [keeps](keep) what changed in it since the last look, which
/// kept `earlier`. Returns what could not be deleted, see [`away::remove`], and what it kept.
///
/// It looks once the files were moved, so that only a program that is in the worktree, or has a
/// file of it open, can still change something. It does not look if the worktree has submodules,
/// because Git does not find their repositories from there.
pub(super) fn remove(
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    git: &TaskGit,
    history: &History,
    keeper: Keeper<'_>,
    earlier: Option<&ChangesKept>,
) -> Result<(Option<String>, Option<ChangesKept>), Error> {
    let worktree = &task.worktree;
    let mut kept = None;
    let look = |moved: &Path| {
        let git = git.moved_to(moved);
        if git.submodules()?.is_empty() {
            kept = keep(store, task.id, &git, history, earlier).map_err(|error| {
                // It goes back.
                let [moved, worktree] = [moved, worktree].map(|it| it.display().to_string());
                error.reworded(describe(&error).replace(&moved, &worktree))
            })?;
        }
        Ok(())
    };
    let left = away::remove(repo, worktree, keeper, &["--force"], look)?;
    Ok((left, kept))
}

#[cfg(test)]
mod tests;
