//! Giving up a task: removing its worktree and keeping its branch, with
//! everything that was not committed yet. A task whose pull request was merged is closed in
//! the same way, but its branch is deleted if the pull request had all of it.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::clean::{
    Outcome, branch_commit, cannot_be_read, check_no_changes, delete_branch, forgotten,
    has_worktree, is_detached, not_removed, with_details, worktrees_on,
};
use super::gone::is_gone;
use super::protocol::{Ended, Problems};
use super::rest::LEFT;
use super::teardown::{Teardown, tear_down};
use crate::Error;
use crate::commit::{commit, undecided};
use crate::config::LoadedConfig;
use crate::event::{PullRequest, StateChanged};
use crate::git::{STATUS, listed, untracked_path};
use crate::lock::ProjectLock;
use crate::prepared::{self, Comparison, made::LeftOut};
use crate::pull_request::merged::was_merged_with;
use crate::pull_request::{AppliedRule, PullRequestStatus};
use crate::retry::Opened;
use crate::start::unrecorded;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::TaskGit;
use crate::transition::{Trigger, allows};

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

pub(super) fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// Where the task that is dropped lives.
pub(crate) struct Place<'a> {
    /// The lock file of the project.
    pub(crate) lock: &'a Path,
    /// Any path inside the repository.
    pub(crate) repo: &'a Path,
    /// The index for [`TaskGit`].
    pub(crate) index: PathBuf,
    /// The configuration as it is now.
    pub(crate) loaded: &'a LoadedConfig,
    /// What happens before the worktree is removed.
    pub(crate) teardown: Teardown<'a>,
}

/// Drops the task `id`: commits what is left in its worktree to its branch, runs the
/// teardown, removes the worktree, and records the `note` of the user. The branch and the logs stay.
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
/// Fails if the state of the task does not allow it, if a file that nook copied into the worktree
/// was edited, as [`History::find_worktree`] does, if nobody can tell whether the worktree is still
/// there, if the changes cannot be committed, if the daemon stops during the teardown, and if
/// git cannot remove the worktree.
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
    let note = note.unwrap_or_else(|| "dropped by the user".to_owned());
    give_up(store, place, &task, note, None)
}

/// Removes the worktree of `task`, and records that it was dropped, with the reason `note` and
/// the `rule` that did it. The caller holds the [`ProjectLock`].
pub(super) fn give_up(
    store: &mut EventStore,
    place: &Place<'_>,
    task: &Task,
    note: String,
    rule: Option<AppliedRule>,
) -> Result<Ended<DropOutcome>, Error> {
    let (outcome, problems) = if task.never_ran() {
        (DropOutcome::Cancelled, Problems::default())
    } else {
        close_worktree(store, place, task)?
    };
    let details = outcome.saved().into_iter().chain(problems.details());
    let mut change = StateChanged::new(task.state, Trigger::Drop, with_details(note, details))?;
    change.rule = rule.map(Box::new);
    let task = store.change_state(task.id, change)?;
    Ok(Ended::new(task, outcome, problems))
}

/// What is said of a task that has a worktree, after its name, if [`why_drop_by_itself`] finds one.
pub(crate) const HAS_WORKTREE: &str =
    "still has the worktree of an earlier run, so drop it by itself first";

/// Why dropping `task`, which waits to start, has to look after a worktree, to be said after its
/// name: Git knows one of it, or the one that Nook made is still there, or nobody can tell. If it
/// is `None`, there is at most its branch, which dropping keeps. The caller holds the
/// [`ProjectLock`].
///
/// # Errors
///
/// Fails if git or SQLite fails.
pub(crate) fn why_drop_by_itself(
    store: &EventStore,
    repo: &Path,
    task: &Task,
) -> Result<Option<String>, Error> {
    let is_listed = has_worktree(repo, task)?;
    // What is there now can be of somebody else if Nook removed its own.
    if !is_listed && !store.history(task.id)?.has_recorded_worktree() {
        return Ok(None);
    }
    Ok(match is_gone(&task.worktree) {
        Ok(true) if !is_listed => None,
        Ok(_) => Some(HAS_WORKTREE.to_owned()),
        Err(why) => Some(format!("may still have work in its worktree: {why}")),
    })
}

/// Removes the worktree that a retry made for the dropped task `id`, before the task goes
/// back to `stop`, the change that dropped it. As in [`drop_task`], the branch stays and
/// gets what is not committed, such as what the setup of the worktree left. Returns `stop`,
/// whose reason then also says which commit has that, and if the teardown failed.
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
    let task = store.task(id)?;
    let (outcome, problems) = close_worktree(store, place, &task)?;
    let details = outcome.saved().into_iter().chain(problems.details());
    Ok(StateChanged {
        reason: with_details(stop.reason, details),
        ..stop
    })
}

/// Whether Nook closes `task` once it is known that the merged `pull_request` has its commit.
/// Otherwise the user decides, whatever was merged: the task still runs, or was in Error. The
/// worktree of such a task can hold what was never checked, also after the user resumed it in vain.
pub(crate) fn may_close_merged(task: &Task, pull_request: &PullRequest) -> bool {
    task.pull_request.as_ref() == Some(pull_request)
        && task.verdict_state() != TaskState::Error
        && allows(task.state, Trigger::Merge)
}

/// Closes the task `id`, whose pull request `pull_request` was merged on GitHub, as
/// [`drop_task`] gives one up: the worktree is removed, and the logs stay. The local branch
/// is deleted if it points to `merged`, the last commit of the pull request when it was
/// merged, as GitHub says. Otherwise it stays, and the reason of the task says why. The
/// local base branch does not matter, because it usually lacks the merge.
///
/// Returns `None` and changes nothing if the [user has to decide](may_close_merged), or if the task
/// has a commit that the [pull request does not have](was_merged_with). It does not matter who pushed
/// the commit, nor whether its gates passed: it is merged. Otherwise `status`, what GitHub said if
/// that is new, is recorded with the change of the state. Nobody asks about a closed task again, and
/// those that are built on it wait until GitHub has named the commit of the merge.
///
/// The caller makes sure that no run of the task goes on, and that it does not start
/// meanwhile.
///
/// # Errors
///
/// Fails as [`drop_task`] does, except for the state of the task, and as [`was_merged_with`] does.
pub(crate) fn close_merged(
    store: &mut EventStore,
    place: &Place<'_>,
    id: TaskId,
    pull_request: &PullRequest,
    merged: &str,
    status: Option<PullRequestStatus>,
) -> Result<Option<Ended<Outcome>>, Error> {
    // Held until the new state is recorded, so that whoever compares the refs never sees the
    // branch gone and the task still open.
    let _lock = ProjectLock::acquire(place.lock)?;
    let task = store.task(id)?;
    let commit = { task.commit.as_deref() }.filter(|_| may_close_merged(&task, pull_request));
    let has_all = commit
        .map(|commit| was_merged_with(place.repo, pull_request, merged, commit))
        .transpose()?;
    if has_all != Some(true) {
        return Ok(None);
    }
    let reason = merged_reason(pull_request);
    let (outcome, problems) = close_worktree(store, place, &task)
        .map_err(|error| or_how_to_close(error, place.repo, &task))?;
    let kept = delete_merged_branch(place.repo, &task.branch, merged)?;
    let branch_deleted = kept.is_none();
    // `was_branch_deleted` needs the problems to be the last.
    let details = outcome.saved().into_iter().chain(kept);
    let reason = with_details(reason, details.chain(problems.details()));
    let change = StateChanged::new(task.state, Trigger::Merge, reason)?;
    let task = store.record_merged(id, status, change)?;
    let outcome = Outcome::Merged { branch_deleted };
    Ok(Some(Ended::new(task, outcome, problems)))
}

/// `error`, because of which the merged `task` was not closed. If its worktree was refused because it
/// has no branch, this says what a person has to do. Nook cannot tell a rebase that goes on from a
/// commit that somebody looked at, and either can have work that is on no branch.
fn or_how_to_close(error: Error, repo: &Path, task: &Task) -> Error {
    let is_refused = matches!(error, Error::Refused { .. });
    if !is_refused || !is_detached(repo, task).unwrap_or(false) {
        return error;
    }
    error.reworded(format!(
        "{error}; finish or abort what is in progress there, such as a rebase, or switch the \
         worktree back to that branch, and then run `nook task clean {}` again",
        task.id
    ))
}

/// The reason of a task that was closed because `pull_request` was merged, without details.
fn merged_reason(pull_request: &PullRequest) -> String {
    format!("PR #{}", pull_request.number)
}

/// Whether Nook deleted the branch of `task` when it closed the task as merged. If not, the
/// reason of the task begins with the detail from [`delete_merged_branch`], or with that about
/// the commit that the pull request does not have.
pub(crate) fn was_branch_deleted(task: &Task) -> bool {
    let Some(pull_request) = &task.pull_request else {
        return false;
    };
    let details = task.reason.strip_prefix(&merged_reason(pull_request));
    let is_about_something_else = |details: &str| {
        let details = details.strip_prefix(" (");
        details.is_some_and(|it| it.starts_with("the teardown ") || it.starts_with(LEFT))
    };
    task.state == TaskState::Merged
        && details.is_some_and(|details| details.is_empty() || is_about_something_else(details))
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

/// Removes the worktree of `task`, and everything else that was made only for it. Returns what
/// did not go well too. The caller holds the [`ProjectLock`].
fn close_worktree(
    store: &mut EventStore,
    place: &Place<'_>,
    task: &Task,
) -> Result<(DropOutcome, Problems), Error> {
    let (outcome, mut problems) = save_and_remove(store, place, task)?;
    problems.add_left(place.teardown.remove_rest(store, task));
    Ok((outcome, problems))
}

/// What a drop finds of the worktree of a task.
pub(super) enum There {
    /// None, or one that is not of this task.
    Nothing,
    /// Git knows it, and its directory is gone.
    OnlyInGit,
    /// Git has [`forgotten`] it. This is what a person is told.
    Forgotten(String),
    /// The directory is there, and Git knows it.
    Worktree,
}

/// Finds out what there is of the worktree of `task`, without looking into it. The caller holds
/// the [`ProjectLock`].
pub(super) fn what_is_there(repo: &Path, task: &Task, history: &History) -> Result<There, Error> {
    let is_listed = has_worktree(repo, task)?;
    if !is_listed && !history.has_recorded_worktree() {
        // What is there now is not of this task.
        return Ok(There::Nothing);
    }
    if is_gone(&task.worktree).map_err(|why| cannot_be_read(&task.worktree, &why))? {
        return Ok(if is_listed {
            There::OnlyInGit
        } else {
            There::Nothing
        });
    }
    Ok(forgotten(repo, task, history)?.map_or(There::Worktree, There::Forgotten))
}

fn save_and_remove(
    store: &mut EventStore,
    place: &Place<'_>,
    task: &Task,
) -> Result<(DropOutcome, Problems), Error> {
    // Before anything is removed, because a later run needs what this may record.
    let history = &unrecorded::complete(store, place.repo, task)?;
    let teardown = Some(&place.teardown);
    let no_worktree = (DropOutcome::NoWorktree, Problems::default());
    match what_is_there(place.repo, task, history)? {
        There::Nothing => return Ok(no_worktree),
        There::OnlyInGit => {
            let problems = tear_down(store, place.repo, task, None, &[], teardown)?;
            return Ok((DropOutcome::WorktreeRemoved { saved: None }, problems));
        }
        There::Forgotten(left) => {
            let problems = Problems {
                left: Some(left),
                ..Problems::default()
            };
            return Ok((DropOutcome::NoWorktree, problems));
        }
        There::Worktree => {}
    }
    let Opened::Worktree { base_commit, git } =
        history.open_worktree(place.repo, task, place.index.clone())?
    else {
        return Ok(no_worktree);
    };
    let settings = history.settings(place.loaded).config.worktree;
    let left_out = LeftOut::new(&settings, history.placed.as_ref());
    let copies = untouched_copies(&git, task, history, left_out.placed())?;
    let merged = history.bases.merged(&git, &base_commit)?;
    git.ensure_on_branch(&task.branch)?;
    if let (_, Some(undecided)) = undecided(&git, task, history, &left_out)? {
        store.record(task.id, undecided)?;
    }
    let recorded = commit(&git, task, &merged, &left_out, history)?;
    let mut not_committed = left_out.made_in(&task.worktree);
    not_committed.extend(copies);
    let untracked = check_no_changes(&git, &not_committed)?;
    let problems = tear_down(store, place.repo, task, Some(&git), &untracked, teardown)?;
    let saved = recorded.created.then_some(recorded.commit);
    Ok((DropOutcome::WorktreeRemoved { saved }, problems))
}

/// The paths that still are as nook left them, also those in submodules. What is untracked at the
/// `prepared` ones is not committed, so this fails if something there is not what nook put there,
/// or cannot be read. Git says nothing of what it ignores, as it often does with a `.env`, so each
/// copy that `HEAD` does not have is compared, whatever Git says. A link that is replaced by
/// something ignored is not, because that is build output like any other.
pub(super) fn untouched_copies(
    git: &TaskGit,
    task: &Task,
    history: &History,
    prepared: &[PathBuf],
) -> Result<HashSet<PathBuf>, Error> {
    let placed = history.placed.as_ref();
    let untouched = placed.map_or_default(|placed| prepared::unchanged(placed, &task.worktree));
    // Compared with the commit, not with what the agent left in the index.
    git.read("HEAD")?;
    // What is in the submodules is compared once the rest is committed.
    let status = git.git(STATUS).args(["--ignore-submodules=dirty"]);
    let status = status.entries()?;
    let changed = status
        .iter()
        .filter_map(|entry| untracked_path(entry))
        .filter(|path| prepared.iter().any(|entry| path.starts_with(entry)))
        .filter(|path| !untouched.contains(*path));
    let copied = placed.iter().flat_map(|placed| &placed.copied);
    let mut copied: Vec<&Path> = copied.map(|file| &*file.path).collect();
    copied.retain(|path| !untouched.contains(*path));
    if !copied.is_empty() {
        let tracked = git.git(["--literal-pathspecs", "ls-files", "-z", "--"]);
        let tracked = tracked.args(&copied).entries()?;
        // A deleted one is no loss.
        copied.retain(|path| {
            let file = fs::symlink_metadata(task.worktree.join(path));
            let is_gone = file.is_err_and(|error| error.kind() == ErrorKind::NotFound);
            !is_gone && !tracked.iter().any(|tracked| Path::new(tracked) == *path)
        });
    }
    let changed: BTreeSet<&Path> = changed.chain(copied).collect();
    let (mut edited, mut unclear) = (Vec::new(), Vec::new());
    for path in changed {
        // It is not among the unchanged ones also if it could not be read just now.
        match prepared::compare(placed, &task.worktree, path) {
            Comparison::Edited => edited.push(path.to_string_lossy()),
            Comparison::Same | Comparison::Unclear => unclear.push(path.to_string_lossy()),
        }
    }
    if !edited.is_empty() {
        return Err(Error::refused(format!(
            "the worktree {} was not removed, because files that Nook copied into it were edited, \
             and Nook does not commit those; copy what you need and delete them:\n{}",
            task.worktree.display(),
            listed(&edited)
        )));
    }
    if !unclear.is_empty() {
        let why = "files that Nook copied into it cannot be read, so nobody can tell whether they \
                   were edited";
        let why = format!("{why}:\n{}", listed(&unclear));
        return Err(not_removed(&task.worktree, &why));
    }
    Ok(untouched)
}

#[cfg(test)]
mod tests;
