//! Dropping a task because a rule about its closed pull request says so.
//!
//! A person who drops a task asked for everything that it does. Nobody asked for a drop by a rule,
//! so one that does not happen has to leave the branch, the index, and the files as they are. The
//! commit of what is not committed comes long before the worktree is removed, so everything that
//! can refuse the drop is looked for first, on a copy of the index and with objects that nobody
//! keeps. And nobody looks at what goes with the worktree, so everything in there needs a proof
//! that it may go, see [`inventory`](super::inventory).
//!
//! What still fails after that has changed something, such as a Git that cannot remove the
//! worktree. Nook does not take a commit back, because it has work that is nowhere else, and does
//! not go on by itself either. It leaves the task to a person and says which commit there is.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::clean::{NOT_ITS_WORKTREE, branch_commit, is_listed, is_locked, not_removed};
use super::drop_task::{
    DropOutcome, Place, There, give_up, short, untouched_copies, what_is_there,
};
use super::inventory::{Inventory, check_gone};
use super::protocol::Ended;
use super::teardown::{IS_LOCKED, check_not_kept};
use crate::Error;
use crate::error::describe;
use crate::prepared::made::LeftOut;
use crate::pull_request::AppliedRule;
use crate::start::unrecorded;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::{TaskGit, read_if_exists};

/// Drops the task `id` as [`drop_task`](super::drop_task()) does, because `rule` says so.
///
/// Returns `None` and changes nothing if a person has decided meanwhile what becomes of the task.
///
/// The caller holds the [`ProjectLock`](crate::lock::ProjectLock), and makes sure that no run of
/// the task goes on and that it does not start meanwhile.
///
/// # Errors
///
/// Fails as [`drop_task`](super::drop_task()) does. [`Error::Refused`] is for a person to solve.
/// After every other error, the next try can go on.
pub(crate) fn drop_by_rule(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    rule: AppliedRule,
) -> Result<Option<Ended<DropOutcome>>, Error> {
    let task = store.task(id)?;
    if !task.waits_for_a_rule_on(rule.pull_request) {
        return Ok(None);
    }
    ensure_droppable(store, place, &task)?;
    let before = branch_commit(place.repo, &task.branch)?;
    let note = format!("dropped by a rule: {rule}");
    let dropped = give_up(store, place, &task, note, Some(rule));
    dropped
        .map(Some)
        .map_err(|error| with_new_commit(place.repo, &task, before.as_deref(), error))
}

/// `error`, or one for a person that also names the commit that Nook has made on the branch of
/// `task` since that was at `before`.
fn with_new_commit(repo: &Path, task: &Task, before: Option<&str>, error: Error) -> Error {
    // A Git that cannot be started now must not give up the rule for good. The commit is on the
    // branch, which stays, and the next try goes on from it.
    let now = branch_commit(repo, &task.branch).ok().flatten();
    let Some(now) = now.filter(|now| Some(&**now) != before) else {
        return error;
    };
    Error::refused(format!(
        "{}; what was not committed is in commit {} on the branch {:?} now, which no check has \
         seen",
        describe(&error),
        short(&now),
        task.branch
    ))
}

/// Fails if something refuses to drop `task`, and changes nothing in its worktree.
fn ensure_droppable(store: &mut EventStore, place: &Place<'_>, task: &Task) -> Result<(), Error> {
    let history = unrecorded::complete(store, place.repo, task)?;
    let base_commit = match what_is_there(place.repo, task, &history)? {
        There::Nothing => {
            // Git can still have what was staged or committed there, and that is not known to be of
            // the task.
            if is_listed(place.repo, &task.worktree)? {
                let why = "its files are gone, and it was not on the branch of the task, so nobody \
                           can tell whether Git has something of it that is nowhere else; drop the \
                           task yourself if you need nothing of it";
                return Err(Error::refused(not_removed(&task.worktree, why).to_string()));
            }
            return Ok(());
        }
        // Nobody can tell what is not committed in it, and the task would be closed all the same.
        There::Forgotten(left) => return Err(Error::refused(left)),
        There::OnlyInGit => {
            if is_locked(place.repo, &task.worktree)? {
                let why = not_removed(&task.worktree, IS_LOCKED);
                return Err(Error::refused(why.to_string()));
            }
            return check_gone(place.repo, &task.worktree, &task.branch);
        }
        There::Worktree => history.base_commit.as_deref(),
    };
    let Some(base_commit) = base_commit else {
        return Ok(());
    };
    let mut git = open(place, task)?;
    match try_commit(&mut git, place, task, &history, base_commit) {
        Err(error) => {
            // This can be certain, also if something else cannot be told now.
            let submodules = git.submodules().unwrap_or_default();
            match check_kept(&git, place, task, &history, &submodules) {
                Err(certain @ Error::Refused { .. }) => Err(certain),
                _ => Err(error),
            }
        }
        Ok(()) => Ok(()),
    }
}

/// Fails if the drop would keep the worktree of `task` whatever is not committed in it.
/// `submodules` are the paths of those that are filled in.
fn check_kept(
    git: &TaskGit,
    place: &Place<'_>,
    task: &Task,
    history: &History,
    submodules: &[PathBuf],
) -> Result<(), Error> {
    let before = history.placed.as_ref();
    let before = before.map_or_default(|placed| &*placed.in_submodules);
    let keeper = place.teardown.keeper(task);
    check_not_kept(git, submodules, before, Some(keeper))
}

/// Opens the worktree of `task` and leaves its index as it is.
fn open(place: &Place<'_>, task: &Task) -> Result<TaskGit, Error> {
    let worktree = &task.worktree;
    let refused = |why| Error::refused(not_removed(worktree, why).to_string());
    let gone = || refused(NOT_ITS_WORKTREE);
    let git = TaskGit::find(gone, place.repo, worktree, place.index.clone());
    let git = git.map_err(|error| {
        if has_no_repository(worktree) {
            gone()
        } else {
            error
        }
    })?;
    git.ensure_on_branch(&task.branch)?;
    if branch_commit(place.repo, &task.branch)?.is_none() {
        return Err(refused("its branch is gone"));
    }
    if git.has_old_index()? {
        return Err(refused(
            "its index is from before what Nook has merged into its branch",
        ));
    }
    if git.is_half_moved()? {
        return Err(refused("it can have files of a merge that was cut off"));
    }
    Ok(git)
}

/// Whether it is certain that the `.git` of `worktree` is gone or leads nowhere.
fn has_no_repository(worktree: &Path) -> bool {
    let is_gone = |path: &Path| {
        fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
    };
    match read_if_exists(&worktree.join(".git")) {
        Ok(None) => true,
        Ok(Some(pointer)) => {
            let pointer = String::from_utf8_lossy(&pointer);
            let git_dir = pointer.strip_prefix("gitdir: ").map(str::trim_end);
            git_dir.is_some_and(|git_dir| is_gone(&worktree.join(git_dir)))
        }
        Err(_) => false,
    }
}

/// Does what the drop does until the worktree is removed, without a commit, and fails if that
/// would fail or would leave something.
fn try_commit(
    git: &mut TaskGit,
    place: &Place<'_>,
    task: &Task,
    history: &History,
    base_commit: &str,
) -> Result<(), Error> {
    let settings = history.settings(place.loaded).config.worktree;
    let left_out = LeftOut::new(&settings, history.placed.as_ref());
    let copies = untouched_copies(git, task, history, left_out.placed())?;
    let merged = history.bases.merged(git, base_commit)?;
    let objects = place.index.with_extension("objects");
    Inventory::check_can_add(git, &left_out)?;
    let tree = git.keep_files(objects, &left_out, Some(&history.expected()))?;
    git.refuse_new_repositories(&merged)?;
    let mut unchanged = left_out.made_in(&task.worktree);
    unchanged.extend(copies);
    // The drop looks for them after the commit, which can have one that `HEAD` lacks now.
    let submodules = git.submodules_in(&tree)?;
    check_kept(git, place, task, history, &submodules)?;
    let inventory = Inventory {
        git,
        branch: &task.branch,
        tree: &tree,
        placed: history.placed.as_ref(),
        left_out: &left_out,
        unchanged,
        keeper: place.teardown.keeper(task),
    };
    inventory.check(submodules)
}
