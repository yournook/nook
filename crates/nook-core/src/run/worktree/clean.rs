use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nook_protocol::event::StateChanged;

use super::away;
use super::entry::git_dir_of;
use super::protocol::{Ended, Problems};
use super::remove_listed;
use super::rest::{Keeper, LEFT};
use super::submodules;
use super::teardown::{Teardown, check_removable, or_change_the_teardown, tear_down};
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Seen, Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::bases::is_ancestor;
use crate::repository::branch::resolve_branch;
use crate::repository::git::{git, listed, untracked_path};
use crate::repository::prepared::{self, made::is_below};
use crate::repository::task_git::ignored::Ignored;
use crate::repository::task_git::{TaskGit, dir_of};
use crate::run::start::unrecorded;
use crate::system::error::describe;
use crate::system::files::{canonical, is_gone, read_if_exists};
use crate::system::lock::ProjectLock;
use crate::system::paths::is_there;

pub use nook_protocol::worktree::clean::*;

pub(super) const NOT_ITS_WORKTREE: &str = "it is no longer a worktree of this repository, so nobody can tell what is not committed in \
     it; delete the directory yourself if you need nothing in it";

/// Nothing is changed until every check has passed. The worktree is the entry of `git worktree
/// list` that has both the task's branch and the task's stored path; the name of the directory is
/// never used. It stays if something in it is not committed, except for what
/// [`prepare`](super::prepare()) recorded and nobody edited since, or if commits of a submodule
/// [may be nowhere else](super::submodules). The branch is deleted only if it still points to the
/// commit that was checked as merged.
///
/// Refused if the task is at another run than the one that was `seen`.
///
/// The caller makes sure that a task that waits for a retry does not start meanwhile. This needs a
/// Tokio runtime.
pub fn clean(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    index: PathBuf,
    seen: impl Into<Seen>,
    base: &str,
    teardown: Option<&Teardown<'_>>,
) -> Result<Ended<Outcome>, Error> {
    let seen = seen.into();
    let (mut task, mut trigger) = cleanable(store, seen.task)?;

    let _lock;
    let (outcome, problems) = if task.never_ran() {
        (Outcome::Cancelled, Problems::default())
    } else {
        // Held until the new state is recorded, so that whoever compares the refs under the lock
        // never sees the branch gone and the task not yet Cleaned. Listing the worktrees needs it
        // too: that fails while another operation has half written `.git/worktrees`.
        _lock = ProjectLock::acquire(lock)?;
        // A decision, a retry, or another clean may have changed the task while this waited.
        (task, trigger) = cleanable(store, seen.task)?;
        seen.ensure_still(&task)?;
        let keeper = teardown.map(|teardown| teardown.keeper(&task));
        if let Some(keeper) = keeper {
            away::forget_if_replaced(repo, &task.worktree, keeper)?;
        }
        let history = unrecorded::complete(store, repo, &task, keeper)?;
        let (outcome, mut problems) =
            remove_worktree_and_branch(store, repo, index, &task, base, &history, teardown)
                .map_err(|error| or_change_the_teardown(error, store, &task))?;
        if let Some(teardown) = teardown {
            problems.add_left(teardown.remove_rest(store, &task));
        }
        (outcome, problems)
    };
    let reason = with_details(outcome.to_string(), problems.details());
    let change = StateChanged::new(task.state, trigger, reason)?;
    let task = store.change_state(seen.task, change)?;
    Ok(Ended::new(task, outcome, problems))
}

pub(super) fn with_details(reason: String, details: impl IntoIterator<Item = String>) -> String {
    let details: Vec<String> = details.into_iter().collect();
    if details.is_empty() {
        return reason;
    }
    format!("{reason} ({})", details.join("; "))
}

fn cleanable(store: &EventStore, id: TaskId) -> Result<(Task, Trigger), Error> {
    let task = store.task(id)?;
    let trigger = if task.state.is_pending() {
        Trigger::Cancel
    } else {
        Trigger::Clean
    };
    StateChanged::new(task.state, trigger, "checking".to_owned()).map_err(|_| {
        Error::other(format!(
            "task {id} is {}; only a waiting or queued task, or one that has ended and is not closed, can be cleaned",
            task.state
        ))
    })?;
    Ok((task, trigger))
}

/// The caller holds the [`ProjectLock`].
fn remove_worktree_and_branch(
    store: &mut EventStore,
    repo: &Path,
    index: PathBuf,
    task: &Task,
    base: &str,
    history: &History,
    teardown: Option<&Teardown<'_>>,
) -> Result<(Outcome, Problems), Error> {
    let branch_commit = branch_commit(repo, &task.branch)?;
    // Without a record, Nook did not make it.
    if history.base_commit.is_none() || !has_worktree(repo, task)? {
        let outcome = if branch_commit.is_some() {
            Outcome::BranchKept(KeptBecause::WorktreeNotFound)
        } else {
            Outcome::NothingFound
        };
        let problems = Problems {
            left: forgotten(repo, task, history)?,
            ..Problems::default()
        };
        return Ok((outcome, problems));
    }
    let mut git = None;
    let mut untracked_prepared = Vec::new();
    if !is_gone(&task.worktree).map_err(|why| cannot_be_read(&task.worktree, &why))? {
        // An agent can have put another repository in the place of its `.git`.
        let gone = || not_removed(&task.worktree, NOT_ITS_WORKTREE);
        let opened = TaskGit::reopen_or(gone, repo, &task.worktree, index)?;
        let git = git.insert(Arc::new(opened));
        let prepared = history.placed.as_ref();
        let unchanged =
            prepared.map_or_default(|prepared| prepared::unchanged(prepared, &task.worktree));
        let ignored = history.ignored_before(task)?;
        untracked_prepared = check_no_changes(git, &unchanged, &ignored)?;
    }
    let base_commit = resolve_branch(repo, base)?;
    let commit = branch_commit.ok_or_else(|| Error::BranchNotFound {
        branch: task.branch.clone(),
    })?;
    let merged = is_ancestor(repo, &commit, &base_commit)?;

    let git = git.as_ref();
    let problems = tear_down(store, repo, task, git, &untracked_prepared, teardown)?;
    // Somebody can have committed in the worktree during the teardown.
    let moved = self::branch_commit(repo, &task.branch)?.is_some_and(|now| now != commit);
    if !merged || moved {
        let base = base.to_owned();
        let outcome = Outcome::BranchKept(KeptBecause::Unmerged { base });
        return Ok((outcome, problems));
    }
    delete_branch(repo, &task.branch, &commit)?;
    Ok((Outcome::BranchDeleted, problems))
}

/// Git compares and deletes in one step, so a commit made in between is not lost. If the branch is
/// an alias of another one, only the alias is deleted.
pub(crate) fn delete_branch(repo: &Path, branch: &str, commit: &str) -> Result<(), Error> {
    let name = format!("refs/heads/{branch}");
    git(repo, ["update-ref", "--no-deref", "-d", &name, commit]).run()
}

/// nook does not delete the directory, because Git forgets a worktree also while its disk is away,
/// and then nobody knows what is not committed.
pub(super) fn forgotten(
    repo: &Path,
    task: &Task,
    history: &History,
) -> Result<Option<String>, Error> {
    let worktree = &task.worktree;
    let is_there = history.has_recorded_worktree() && fs::symlink_metadata(worktree).is_ok();
    if !is_there || is_listed(repo, worktree)? {
        return Ok(None);
    }
    Ok(Some(not_known(worktree)))
}

pub(super) fn not_known(worktree: &Path) -> String {
    format!(
        "{LEFT}{}: Git no longer knows it as a worktree, so delete it if you need nothing in it",
        worktree.display()
    )
}

/// The caller holds the [`ProjectLock`]. Returns what could not be deleted, see
/// [`rest::delete`](super::rest::delete).
///
/// Git has to be forced if one of the files cannot be moved away, such as one in a read-only
/// directory. So everything that Git would refuse is looked for right before, with `git`, which is
/// `None` if the directory of the worktree is gone. Git also refuses a worktree with submodules.
/// Only a [teardown](tear_down) removes one.
pub(super) fn remove_worktree(
    repo: &Path,
    worktree: &Path,
    git: Option<&TaskGit>,
    (untracked_prepared, ignored): (&[PathBuf], &Ignored),
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<Option<String>, Error> {
    let Some(git) = git else {
        return submodules::remove_gone(repo, worktree, before, keeper);
    };
    let mut left = None;
    prepared::set_aside(worktree, untracked_prepared, |stuck| {
        let options: &[&str] = if stuck.is_empty() {
            &[]
        } else {
            check_removable(git, (stuck, ignored), before, keeper)?;
            &["--force"]
        };
        left = remove_listed(repo, options, worktree, keeper)?;
        Ok(())
    })?;
    Ok(left)
}

/// Also fails if nobody can tell, as with a damaged submodule. Returns the untracked files at or
/// below `prepared` and those that were `ignored` before, which are no change.
///
/// The error is [`Error::Refused`] if a commit of nook does not have one of the changes either,
/// because it is in a submodule or outside the patterns of a sparse checkout.
pub(super) fn check_no_changes(
    git: &TaskGit,
    prepared: &HashSet<PathBuf>,
    ignored: &Ignored,
) -> Result<Vec<PathBuf>, Error> {
    let found = Found::besides(git, prepared, ignored)?;
    if found.changes.is_empty() {
        return Ok(found.ours);
    }
    let why = git.why_not_committed(&found.changes);
    let is_certain = |change: &&String| can_be_read(git.worktree(), change);
    let needs_a_person = !why.is_empty() || found.in_submodules().any(|it| is_certain(&it));
    let text = found.not_removed(git, &why);
    Err(if needs_a_person {
        Error::refused(text)
    } else {
        Error::other(text)
    })
}

/// What is not committed in a worktree.
#[derive(Debug)]
pub(super) struct Found {
    /// The untracked files that nook or the setup put there, or that were ignored before.
    pub(super) ours: Vec<PathBuf>,
    /// Entries of `git status`.
    pub(super) changes: Vec<String>,
    submodules: Vec<PathBuf>,
}

impl Found {
    /// What is untracked at or below `prepared` is no change, and neither is what was `ignored`
    /// before and is not in the last commit. Fails if nobody can tell.
    pub(super) fn besides(
        git: &TaskGit,
        prepared: &HashSet<PathBuf>,
        ignored: &Ignored,
    ) -> Result<Self, Error> {
        let found = git.uncommitted();
        let found = found.map_err(|error| not_removed(git.worktree(), &describe(&error)))?;
        let mut ours = Vec::new();
        let mut changes = Vec::new();
        for entry in found.changes {
            let was_ignored = ignored.has(path_of(&entry)) && !is_in(&found.submodules, &entry);
            match untracked_path(&entry) {
                Some(path) if was_ignored || is_below(prepared, path) => {
                    ours.push(path.to_path_buf());
                }
                _ if was_ignored && is_only_staged_as_new(&entry) => {}
                _ => changes.push(entry),
            }
        }
        Ok(Self {
            ours,
            changes,
            submodules: found.submodules,
        })
    }

    /// What was `ignored` once is no change either, also if the last commit has it, apart from what
    /// is in a submodule.
    pub(super) fn leave_out(&mut self, ignored: &Ignored) {
        let submodules = &self.submodules;
        self.changes
            .retain(|change| is_in(submodules, change) || !ignored.has(path_of(change)));
    }

    /// Also a submodule that has another commit checked out.
    pub(super) fn in_submodules(&self) -> impl Iterator<Item = &String> {
        { self.changes.iter() }.filter(|change| is_in(&self.submodules, change))
    }

    /// Whether `change` is of a submodule as a whole, which a commit around it has.
    pub(super) fn is_submodule(&self, change: &str) -> bool {
        { self.submodules.iter() }.any(|submodule| submodule == path_of(change))
    }

    /// `why` is from [`TaskGit::why_not_committed`].
    pub(super) fn not_removed(&self, git: &TaskGit, why: &str) -> String {
        format!(
            "the worktree {} has uncommitted changes and was not removed:\n{}{why}",
            git.worktree().display(),
            listed(&self.changes)
        )
    }
}

fn is_in(submodules: &[PathBuf], change: &str) -> bool {
    { submodules.iter() }.any(|submodule| path_of(change).starts_with(submodule))
}

/// Not in the last commit, and not in conflict.
fn is_only_staged_as_new(change: &str) -> bool {
    ["A ", "AM", "AD", " A"].contains(&change.get(..2).unwrap_or_default())
}

/// An entry of `git status` begins with two letters and a space.
fn path_of(change: &str) -> &Path {
    Path::new(change.get(3..).unwrap_or_default())
}

/// A `change` that deletes the file counts as readable. Git takes a file that it cannot read for a
/// changed one.
pub(super) fn can_be_read(worktree: &Path, change: &str) -> bool {
    let path = worktree.join(path_of(change));
    match fs::symlink_metadata(&path) {
        Ok(found) => !found.is_file() || read_if_exists(&path).is_ok(),
        Err(error) => matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    }
}

pub(super) fn not_removed(worktree: &Path, why: &str) -> Error {
    let worktree = worktree.display();
    Error::other(format!(
        "the worktree {worktree} was not removed, because {why}"
    ))
}

pub(super) fn cannot_be_read(worktree: &Path, why: &str) -> Error {
    not_removed(
        worktree,
        &format!("nobody can tell what is not committed in it: {why}"),
    )
}

pub(crate) fn branch_commit(repo: &Path, branch: &str) -> Result<Option<String>, Error> {
    match resolve_branch(repo, branch) {
        Ok(commit) => Ok(Some(commit)),
        Err(Error::BranchNotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn has_worktree(repo: &Path, task: &Task) -> Result<bool, Error> {
    let list = list_worktrees(repo)?;
    if on_branch(&list, &task.branch).contains(&canonical(&task.worktree)) {
        return Ok(true);
    }
    // It can have another branch. This fails if Git only could not read the entry.
    is_in_list(repo, &list, &task.worktree).map(|_| false)
}

/// Git writes the index once it has written the files.
pub(crate) fn has_index(worktree: &Path) -> Result<bool, Error> {
    let index = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
    is_there(&git(worktree, index).path()?)
}

/// Also `false` for a worktree without a branch, as in the middle of a rebase, and for one that is
/// gone.
pub(crate) fn is_on_another_branch(repo: &Path, task: &Task) -> Result<bool, Error> {
    let own = format!("branch refs/heads/{}", task.branch);
    let head = head_of_worktree(repo, task)?;
    Ok(head.is_some_and(|head| head != DETACHED && head != own.as_bytes()))
}

pub(super) fn is_detached(repo: &Path, task: &Task) -> Result<bool, Error> {
    Ok(head_of_worktree(repo, task)?.is_some_and(|head| head == DETACHED))
}

const DETACHED: &[u8] = b"detached";

/// Its `branch`, or [`DETACHED`]. `None` if there is no such worktree.
fn head_of_worktree(repo: &Path, task: &Task) -> Result<Option<Vec<u8>>, Error> {
    let list = list_worktrees(repo)?;
    let worktree = canonical(&task.worktree);
    // In each entry, the `worktree` field comes first.
    let mut is_it = false;
    for field in list.split(|&byte| byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            is_it = canonical(Path::new(OsStr::from_bytes(path))) == worktree;
        } else if is_it && (field == DETACHED || field.starts_with(b"branch ")) {
            // Git also lists one whose directory is gone.
            return Ok(task.worktree.is_dir().then(|| field.to_vec()));
        }
    }
    Ok(None)
}

pub(super) fn list_worktrees(repo: &Path) -> Result<Vec<u8>, Error> {
    let list = git(repo, ["worktree", "list", "--porcelain", "-z"]);
    list.reads_worktrees().bytes()
}

pub(crate) fn worktrees_on(repo: &Path, branch: &str) -> Result<Vec<PathBuf>, Error> {
    Ok(on_branch(&list_worktrees(repo)?, branch))
}

fn on_branch(list: &[u8], branch: &str) -> Vec<PathBuf> {
    let expected_branch = format!("refs/heads/{branch}");
    let mut found = Vec::new();
    let mut listed: Option<PathBuf> = None;
    for field in list.split(|&byte| byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            listed = Some(canonical(Path::new(OsStr::from_bytes(path))));
        } else if field.strip_prefix(b"branch ") == Some(expected_branch.as_bytes()) {
            found.extend(listed.take());
        }
    }
    found
}

/// Also true if the directory of `worktree` is gone. Fails if Git left the worktree out or could
/// have, because it cannot read an entry.
pub(super) fn is_listed(repo: &Path, worktree: &Path) -> Result<bool, Error> {
    is_in_list(repo, &list_worktrees(repo)?, worktree)
}

fn is_in_list(repo: &Path, list: &[u8], worktree: &Path) -> Result<bool, Error> {
    let path = canonical(worktree);
    let is_listed = list
        .split(|&byte| byte == 0)
        .filter_map(|field| field.strip_prefix(b"worktree "))
        .any(|listed| canonical(Path::new(OsStr::from_bytes(listed))) == path);
    if is_listed {
        return Ok(true);
    }
    match git_dir_of(&dir_of(repo, "--git-common-dir")?, worktree)? {
        None => Ok(false),
        Some(git_dir) => Err(Error::other(format!(
            "Git could not read what {} says about the worktree {} just now",
            git_dir.display(),
            worktree.display()
        ))),
    }
}

/// Git locks a worktree itself while it makes it.
pub(crate) fn is_locked(repo: &Path, worktree: &Path) -> Result<bool, Error> {
    let list = list_worktrees(repo)?;
    let worktree = canonical(worktree);
    let mut is_it = false;
    for field in list.split(|&byte| byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            is_it = canonical(Path::new(OsStr::from_bytes(path))) == worktree;
        } else if is_it && field.starts_with(b"locked") {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
