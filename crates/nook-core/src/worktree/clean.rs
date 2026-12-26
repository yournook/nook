//! Ending a task: removing its worktree, and its branch if that is merged.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::gone::is_gone;
use super::protocol::{Ended, Problems};
use super::remove_listed;
use super::rest::{Keeper, LEFT};
use super::submodules;
use super::teardown::{Teardown, check_removable, tear_down};
use crate::Error;
use crate::bases::is_ancestor;
use crate::branch::resolve_branch;
use crate::error::describe;
use crate::event::StateChanged;
use crate::git::{git, listed, untracked_path};
use crate::lock::ProjectLock;
use crate::prepared::{self, made::is_below};
use crate::start::unrecorded;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;
use crate::transition::Trigger;

/// What [`clean`] did to the worktree and branch of a task.
///
/// Part of the wire format of [`crate::protocol`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The task was waiting or queued and had never run, so it was cancelled. Nothing
    /// existed in git.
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
            Self::Cancelled => f.write_str("cancelled before it started"),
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

/// Cleans `task`: cancels it if it is waiting or queued, otherwise removes its
/// worktree and, if the branch is merged into the local branch `base`, deletes the
/// branch.
///
/// A task that waits for its first run has nothing in git, so only its state
/// changes. One that waits for a retry is treated like one that has ended. The
/// caller makes sure that it does not start meanwhile. For these, the worktree is the
/// entry of `git worktree list` that has both the task's branch and the task's stored
/// path; the name of the directory is never used. A worktree with uncommitted changes,
/// untracked files and those in submodules included, is not removed, and neither is one
/// with a submodule that cannot be compared or whose commits
/// [may be nowhere else](super::submodules). The untracked copies and links that
/// [`prepare`](super::prepare()) recorded, and what it recorded of the setup, are no such
/// change while they are as recorded, and they are removed with the worktree; a link is
/// removed itself, never the directory it points to. A copy that was edited since is a
/// change. The branch is deleted only by its exact name and only if it still points to
/// the commit that was checked as merged; otherwise it is kept, and so is a branch whose
/// worktree was not found, because it may not be the task's own. Nothing is
/// changed until every check has passed. The logs of the task are kept.
///
/// With a `teardown`, its command then runs in the worktree. The worktree is removed even if
/// that fails, and the reason of the task says so. Only if a commit that was made in a submodule
/// meanwhile would be lost, it stays, and this fails. The processes and the temporary files that
/// the task left go too. This needs a Tokio runtime.
///
/// `repo` is any path inside the repository, `index` is as for [`TaskGit::open`], and `lock` is
/// the lock file of the project, from
/// [`NookDir::project_lock`](crate::paths::NookDir::project_lock).
/// Removing the worktree and the branch holds the [`ProjectLock`], so it waits
/// for another operation that changes the repository's metadata. Cancelling a
/// task that has never run does not take it.
///
/// # Errors
///
/// Fails if the project lock cannot be taken, if there is no such task, if it is
/// Preparing, Running, Verifying, or already Cleaned, if the worktree has uncommitted
/// changes, is no longer one of the repository, or cannot be looked up, if a prepared file
/// cannot be removed, if `base` is not a local branch, if the daemon stops during the teardown,
/// and if git cannot be run or a git command fails. Also fails as [`EventStore::change_state`]
/// does.
pub fn clean(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    index: PathBuf,
    id: TaskId,
    base: &str,
    teardown: Option<&Teardown<'_>>,
) -> Result<Ended<Outcome>, Error> {
    let (mut task, mut trigger) = cleanable(store, id)?;

    let _lock;
    let (outcome, problems) = if task.never_ran() {
        (Outcome::Cancelled, Problems::default())
    } else {
        // Held until the new state is recorded, so that whoever compares the
        // refs under the lock never sees the branch gone and the task not yet
        // Cleaned. Listing the worktrees needs it too: that fails while another
        // operation has half written `.git/worktrees`, just as removing does.
        _lock = ProjectLock::acquire(lock)?;
        // A decision or another clean may have changed the task while this
        // waited, and the new state must not be recorded from an old one.
        (task, trigger) = cleanable(store, id)?;
        let history = unrecorded::complete(store, repo, &task)?;
        let (outcome, mut problems) =
            remove_worktree_and_branch(store, repo, index, &task, base, &history, teardown)?;
        if let Some(teardown) = teardown {
            problems.add_left(teardown.remove_rest(store, &task));
        }
        (outcome, problems)
    };
    let reason = with_details(outcome.to_string(), problems.details());
    let change = StateChanged::new(task.state, trigger, reason)?;
    let task = store.change_state(id, change)?;
    Ok(Ended::new(task, outcome, problems))
}

/// `reason` with the `details` after it, if there are any.
pub(super) fn with_details(reason: String, details: impl IntoIterator<Item = String>) -> String {
    let details: Vec<String> = details.into_iter().collect();
    if details.is_empty() {
        return reason;
    }
    format!("{reason} ({})", details.join("; "))
}

/// Reads task `id` and the trigger that cleans it, or fails if its state cannot
/// be cleaned.
fn cleanable(store: &EventStore, id: TaskId) -> Result<(Task, Trigger), Error> {
    let task = store.task(id)?;
    let trigger = if task.state.is_pending() {
        Trigger::Cancel
    } else {
        Trigger::Clean
    };
    StateChanged::new(task.state, trigger, "checking".to_owned()).map_err(|_| {
        Error::other(format!(
            "task {id} is {}; only a waiting, queued, passed, failed, or error task can be cleaned",
            task.state
        ))
    })?;
    Ok((task, trigger))
}

/// Returns what did not go well too. The caller holds the [`ProjectLock`].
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
        let why = "it is no longer a worktree of this repository, so nobody can tell what is not \
                   committed in it; delete the directory yourself if you need nothing in it";
        let gone = || not_removed(&task.worktree, why);
        let git = git.insert(TaskGit::reopen_or(gone, repo, &task.worktree, index)?);
        let prepared = history.placed.as_ref();
        let unchanged =
            prepared.map_or_default(|prepared| prepared::unchanged(prepared, &task.worktree));
        untracked_prepared = check_no_changes(git, &unchanged)?;
    }
    let base_commit = resolve_branch(repo, base)?;
    let branch_commit = branch_commit.ok_or_else(|| Error::BranchNotFound {
        branch: task.branch.clone(),
    })?;
    let merged = is_ancestor(repo, &branch_commit, &base_commit)?;

    let git = git.as_ref();
    let problems = tear_down(store, repo, task, git, &untracked_prepared, teardown)?;
    if !merged {
        let base = base.to_owned();
        let outcome = Outcome::BranchKept(KeptBecause::Unmerged { base });
        return Ok((outcome, problems));
    }
    delete_branch(repo, &task.branch, &branch_commit)?;
    Ok((Outcome::BranchDeleted, problems))
}

/// Deletes the local branch `branch` if it still points to `commit`. Git compares and
/// deletes in one step, so a commit made in between is not lost. If the branch is an alias
/// of another one, only the alias is deleted.
pub(crate) fn delete_branch(repo: &Path, branch: &str, commit: &str) -> Result<(), Error> {
    let name = format!("refs/heads/{branch}");
    git(repo, ["update-ref", "--no-deref", "-d", &name, commit]).run()
}

/// Names the directory of `task` for the user if it is there and Git has forgotten the worktree,
/// as when Nook was killed while Git removed it. Nook does not delete it, because Git forgets a
/// worktree also while its disk is away, and then nobody knows what is not committed.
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
    Ok(Some(format!(
        "{LEFT}{}: Git no longer knows it as a worktree, so delete it if you need nothing in it",
        worktree.display()
    )))
}

/// Removes `worktree`, with the files and links at `untracked_prepared` in it. Git
/// refuses if anything else is not committed, and then nothing changes. The caller
/// holds the [`ProjectLock`]. Returns what could not be deleted, see
/// [`rest::delete`](super::rest::delete).
///
/// Git has to be forced if one of the files cannot be moved away, such as one in a read-only
/// directory. So everything that Git would refuse is looked for right before, with `git`, which is
/// `None` if the directory of the worktree is gone. Git also refuses a worktree with submodules.
/// Only a [teardown](tear_down) removes one. `before` is as for [`submodules::check`].
pub(super) fn remove_worktree(
    repo: &Path,
    worktree: &Path,
    git: Option<&TaskGit>,
    untracked_prepared: &[PathBuf],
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
            check_removable(git, stuck, before, keeper)?;
            &["--force"]
        };
        left = remove_listed(repo, options, worktree, keeper)?;
        Ok(())
    })?;
    Ok(left)
}

/// Fails if the worktree of `git` or a submodule in it has uncommitted changes other than
/// untracked files at or below `prepared`, the paths of what nook and the setup put there. Also
/// fails if nobody can tell, as with a damaged submodule. Returns those untracked files.
pub(super) fn check_no_changes(
    git: &TaskGit,
    prepared: &HashSet<PathBuf>,
) -> Result<Vec<PathBuf>, Error> {
    let worktree = git.worktree();
    let found = git
        .uncommitted()
        .map_err(|error| not_removed(worktree, &describe(&error)))?;
    let mut ours = Vec::new();
    let mut changes = Vec::new();
    for entry in found {
        match untracked_path(&entry) {
            Some(path) if is_below(prepared, path) => ours.push(path.to_path_buf()),
            _ => changes.push(entry),
        }
    }
    if changes.is_empty() {
        return Ok(ours);
    }
    Err(Error::other(format!(
        "the worktree {} has uncommitted changes and was not removed:\n{}{}",
        worktree.display(),
        listed(&changes),
        git.why_not_committed(&changes)
    )))
}

pub(super) fn not_removed(worktree: &Path, why: &str) -> Error {
    let worktree = worktree.display();
    Error::other(format!(
        "the worktree {worktree} was not removed, because {why}"
    ))
}

/// The error for a `worktree` of which [`is_gone`] cannot tell whether it is there, because of
/// `why`.
pub(super) fn cannot_be_read(worktree: &Path, why: &str) -> Error {
    not_removed(
        worktree,
        &format!("nobody can tell what is not committed in it: {why}"),
    )
}

/// The commit of the local branch `branch`, or `None` if it does not exist.
pub(crate) fn branch_commit(repo: &Path, branch: &str) -> Result<Option<String>, Error> {
    match resolve_branch(repo, branch) {
        Ok(commit) => Ok(Some(commit)),
        Err(Error::BranchNotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `git worktree list` has an entry with the task's branch and the
/// task's stored worktree path.
pub(crate) fn has_worktree(repo: &Path, task: &Task) -> Result<bool, Error> {
    Ok(worktrees_on(repo, &task.branch)?.contains(&canonical(&task.worktree)))
}

/// The worktrees in `git worktree list` that have the local branch `branch` checked out.
pub(crate) fn worktrees_on(repo: &Path, branch: &str) -> Result<Vec<PathBuf>, Error> {
    let list = git(repo, ["worktree", "list", "--porcelain", "-z"]).bytes()?;
    let expected_branch = format!("refs/heads/{branch}");
    let mut found = Vec::new();
    // In each entry, the `worktree` field comes before the `branch` field.
    let mut listed: Option<PathBuf> = None;
    for field in list.split(|&byte| byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            listed = Some(canonical(Path::new(OsStr::from_bytes(path))));
        } else if field.strip_prefix(b"branch ") == Some(expected_branch.as_bytes()) {
            found.extend(listed.take());
        }
    }
    Ok(found)
}

/// Whether `git worktree list` has `worktree`, also if its directory is gone.
pub(super) fn is_listed(repo: &Path, worktree: &Path) -> Result<bool, Error> {
    let list = git(repo, ["worktree", "list", "--porcelain", "-z"]).bytes()?;
    let worktree = canonical(worktree);
    Ok(list
        .split(|&byte| byte == 0)
        .filter_map(|field| field.strip_prefix(b"worktree "))
        .any(|path| canonical(Path::new(OsStr::from_bytes(path))) == worktree))
}

/// Whether `git worktree list` has `worktree` as locked, also if its directory is gone. Git locks
/// a worktree itself while it makes it.
pub(crate) fn is_locked(repo: &Path, worktree: &Path) -> Result<bool, Error> {
    let list = git(repo, ["worktree", "list", "--porcelain", "-z"]).bytes()?;
    let worktree = canonical(worktree);
    // In each entry, the `worktree` field comes first.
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

/// The canonical form of `path`, which git prints for worktrees. If `path` no
/// longer exists, that of the nearest directory above it that does is used.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    path.canonicalize()
        .unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical(parent).join(name),
            _ => path.to_path_buf(),
        })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    use nook_test_support::{TempHome, TestRepo};

    use super::{branch_commit, canonical, delete_branch, is_listed, is_locked, remove_worktree};
    use crate::task_git::TaskGit;

    /// The system says without links where a process works, also after the directories are gone.
    #[test]
    fn a_link_above_directories_that_are_gone_is_resolved() {
        let home = TempHome::new();
        fs::create_dir(home.path().join("disk")).unwrap();
        let link = home.path().join("link");
        std::os::unix::fs::symlink("disk", &link).unwrap();
        let home = home.path().canonicalize().unwrap();
        for below in ["", "app", "app/worktrees/nook-1"] {
            assert_eq!(canonical(&link.join(below)), home.join("disk").join(below));
        }
    }

    /// Git is forced only if nothing else would be lost.
    #[test]
    fn a_prepared_file_in_a_read_only_directory_goes_with_the_worktree_but_not_with_a_change() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "x").commit("one");
        let worktree = home.path().join("worktree");
        repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
        let mods = worktree.join("mods");
        fs::create_dir(&mods).unwrap();
        fs::write(mods.join("file"), "x").unwrap();
        fs::set_permissions(&mods, fs::Permissions::from_mode(0o500)).unwrap();
        let git = TaskGit::open(&worktree, home.path().join("index")).unwrap();
        let prepared = [PathBuf::from("mods/file")];
        let remove = || remove_worktree(repo.path(), &worktree, Some(&git), &prepared, &[], None);

        fs::write(worktree.join("code"), "changed").unwrap();
        let error = remove().unwrap_err().to_string();
        assert!(error.contains("uncommitted changes"), "{error}");
        assert!(mods.join("file").exists());

        fs::write(worktree.join("code"), "x").unwrap();
        assert_eq!(remove().unwrap(), None);
        assert!(!worktree.exists());
    }

    #[test]
    fn only_the_worktree_that_is_locked_counts_as_locked() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "one").commit("one");
        let [before, locked, after] = ["a", "b", "c"].map(|name| {
            let worktree = home.path().join(name);
            repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
            worktree
        });
        let is_locked = |worktree| is_locked(repo.path(), worktree).unwrap();
        assert!(!is_locked(&locked));

        repo.git(&["worktree", "lock", locked.to_str().unwrap()]);

        assert!(is_locked(&locked));
        assert!(!is_locked(&before) && !is_locked(&after));
    }

    #[test]
    fn a_branch_that_moved_after_it_was_compared_is_not_deleted() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let compared = repo.write("file", "one").commit("one");
        repo.git(&["switch", "-q", "-c", "task"]);
        let moved = repo.write("file", "two").commit("two");
        repo.git(&["switch", "-q", "main"]);

        let deleted = delete_branch(repo.path(), "task", &compared);

        let message = deleted.unwrap_err().to_string();
        let failed = format!("git update-ref --no-deref -d refs/heads/task {compared} failed: ");
        assert!(message.starts_with(&failed), "{message}");
        assert!(message.contains("but expected"), "{message}");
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

    #[test]
    fn a_worktree_is_listed_until_git_forgets_it_also_without_its_directory() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "one").commit("one");
        let worktree = home.path().join("trial");
        assert!(!is_listed(repo.path(), &worktree).unwrap());

        repo.git(&["worktree", "add", "--detach", worktree.to_str().unwrap()]);
        assert!(is_listed(repo.path(), &worktree).unwrap());

        fs::remove_dir_all(&worktree).unwrap();
        assert!(is_listed(repo.path(), &worktree).unwrap());

        repo.git(&["worktree", "prune"]);
        assert!(!is_listed(repo.path(), &worktree).unwrap());
    }
}
