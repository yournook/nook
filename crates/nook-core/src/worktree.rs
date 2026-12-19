//! Creating the branch and worktree of a task.
//!
//! A task works on its own branch in its own worktree. The branch maps to the
//! directory by replacing every `/` with `-`, so `nook/1` lives in
//! `<data dir>/worktrees/<project>/nook-1`. The mapping is not injective
//! (`feature/login` and `feature-login` share a directory), and it is applied
//! once, when the task is created. After that the branch and the directory are
//! both read from the stored task and neither is derived from the other.
//!
//! Only local refs are used and nothing is fetched, so creating a worktree
//! works offline and never moves a branch.
//!
//! A new worktree then gets prepared, in this order: the files of
//! `worktree.copy` are copied from the original repository, the directories of
//! `worktree.shared` are symlinked to it, and `worktree.setup` runs in the
//! worktree. A failed step stops the preparation and moves the task to Error.
//! What was copied and linked is recorded as an event of the task.
//!
//! [`clean`] ends a task: it cancels a queued one, and for a finished one it
//! removes the worktree and deletes the branch only if it is merged into the
//! base. The worktree is found through the stored task, never by name. The
//! recorded copies and links do not count as changes while they are as
//! prepared, so they go with the worktree.
//!
//! [`create`] and [`clean`] change the repository's metadata, so each holds the
//! [`ProjectLock`] of the project while it works: they run one at a time per
//! project and in parallel across projects. `prepare` and everything that
//! happens inside a worktree do not take it.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::time::sleep;

use crate::Error;
use crate::config::{self, Config};
use crate::daemon::Supervisor;
use crate::environment::{Environment, TaskVariables};
use crate::error::describe;
use crate::event::{Event, StateChanged, WorktreePrepared};
use crate::git::{failure, git, git_line, run, run_git, untracked_path};
use crate::lock::ProjectLock;
use crate::prepared::{self, SetAside};
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;
use crate::transition::Trigger;

/// A valid name for the local branch of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchName(String);

impl BranchName {
    /// Checks that `name` is a branch name git accepts and that it stays what
    /// it was written as.
    ///
    /// Names such as `@{-1}`, which git would expand to another branch, are
    /// refused, and so are names that start with `-`, which git would take for
    /// an option.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidBranchName`] if the name is not valid and
    /// [`Error::Git`] if git cannot be run.
    pub fn parse(repo: &Path, name: &str) -> Result<Self, Error> {
        let invalid = || Error::InvalidBranchName {
            branch: name.to_owned(),
        };
        if name.starts_with('-') {
            return Err(invalid());
        }
        let output = run(repo, &["check-ref-format", "--branch", name])?;
        let expanded = String::from_utf8_lossy(&output.stdout);
        if output.status.success() && expanded.trim() == name {
            Ok(Self(name.to_owned()))
        } else {
            Err(invalid())
        }
    }

    /// The default branch name of a task, `nook/<id>`.
    #[must_use]
    pub fn for_task(id: TaskId) -> Self {
        Self(format!("nook/{id}"))
    }

    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name of the worktree directory: the branch name with every `/`
    /// replaced by `-`.
    #[must_use]
    pub fn dir_name(&self) -> String {
        self.0.replace('/', "-")
    }
}

/// The local branch that task branches start from: `worktree.base` if the
/// configuration sets it, else the repository's default branch.
///
/// # Errors
///
/// Returns [`Error::DefaultBranchNotFound`] if no default branch can be
/// determined, and [`Error::Git`] if git cannot be run.
pub fn base_branch(repo: &Path, config: &Config) -> Result<String, Error> {
    match &config.worktree.base {
        Some(base) => Ok(base.clone()),
        None => config::default_branch(repo),
    }
}

/// Creates the branch and the worktree of `task`, starting at the local
/// branch `base`, and returns the full hash of the commit the branch starts at.
///
/// The branch and the directory are taken from the stored task. Nothing is
/// fetched, and an existing branch or directory is never reused or replaced.
/// `repo` is any path inside the repository, and `lock` the lock file of the
/// project, from [`NookDir::project_lock`](crate::paths::NookDir::project_lock).
/// The whole function holds the [`ProjectLock`], so it waits for another
/// operation that changes the repository's metadata.
///
/// # Errors
///
/// Returns [`Error::ProjectLock`] if the project lock cannot be taken,
/// [`Error::BranchNotFound`] if `base` is not a local branch,
/// [`Error::WorktreeExists`] if anything exists at the worktree path,
/// [`Error::BranchExists`] if the task's branch exists,
/// [`Error::NonUtf8Path`] if the worktree path is not UTF-8,
/// [`Error::CreateWorktreeDir`] if the parent directory cannot be created,
/// and [`Error::Git`] if git cannot be run or `git worktree add` fails.
pub fn create(lock: &Path, repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
    let _lock = ProjectLock::acquire(lock)?;
    let base_commit = config::resolve_branch(repo, base)?;
    // `symlink_metadata` so that a dangling symlink counts as taken.
    if std::fs::symlink_metadata(&task.worktree).is_ok() {
        return Err(Error::WorktreeExists {
            path: task.worktree.clone(),
        });
    }
    let branch_ref = format!("refs/heads/{}", task.branch);
    if git_line(repo, &["rev-parse", "--verify", "--quiet", &branch_ref])?.is_some() {
        return Err(Error::BranchExists {
            branch: task.branch.clone(),
        });
    }
    if let Some(parent) = task.worktree.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|source| Error::CreateWorktreeDir {
                path: parent.to_path_buf(),
                source,
            })?;
    }
    let worktree = task.worktree.to_str().ok_or_else(|| Error::NonUtf8Path {
        path: task.worktree.clone(),
    })?;
    // The commit hash, not the branch name, so the start point cannot move
    // or be ambiguous.
    let args = [
        "worktree",
        "add",
        "--quiet",
        "-b",
        &task.branch,
        worktree,
        &base_commit,
    ];
    let output = run(repo, &args)?;
    if !output.status.success() {
        return Err(Error::Git {
            command: args.join(" "),
            detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    tracing::debug!(branch = %task.branch, %base_commit, "created the worktree {}", task.worktree.display());
    Ok(base_commit)
}

/// One preparation of a worktree.
#[derive(Debug, Clone, Copy)]
pub struct Preparation<'a> {
    /// The task, which must be Preparing and have the worktree that [`create`]
    /// made.
    pub task: &'a Task,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The absolute root of the original repository's working tree, so that the
    /// symlinks do not depend on the working directory.
    pub repo: &'a Path,
    /// What to prepare.
    pub config: &'a config::Worktree,
    /// The environment of the project, with its `[env]` applied.
    pub environment: &'a Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
}

/// Prepares the worktree of a task after [`create`]: copies the files of
/// `worktree.copy` from the repository, symlinks the directories of
/// `worktree.shared` to it, and runs `worktree.setup` in the worktree with the
/// same environment as the agent and the checks. The output of setup goes to
/// `setup.stdout` and `setup.stderr` in the log directory.
///
/// The copies and links are recorded in `store` for [`clean`], before setup
/// runs and again after it if setup changed them.
///
/// If a step fails, the task moves to Error with the failure as the reason, and
/// the failure is returned. On success the state does not change; whoever starts
/// the agent records that preparation succeeded. If setup still runs when its
/// timeout passes or `cancel` completes, the task moves to Error. However setup
/// ends, its whole process group is stopped, so that a process it left behind
/// cannot change the worktree later.
///
/// # Errors
///
/// Returns [`Error::CopyFileMissing`] and [`Error::SharedDirMissing`] for an
/// entry that is not in the repository, [`Error::PrepareWorktree`] if a file
/// cannot be copied or a link cannot be made, [`Error::OpenTaskLog`] if a log
/// cannot be opened, [`Error::SetupFailed`] if setup does not exit with
/// success, [`Error::SetupTimedOut`] if it takes too long,
/// [`Error::Interrupted`] if `cancel` stopped it, and the errors of starting,
/// recording, and stopping the process. It also returns the errors of
/// [`EventStore::change_state`].
pub async fn prepare(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: Preparation<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<(), Error> {
    let result = run_steps(supervisor, store, &preparation, cancel).await;
    if let Err(error) = &result {
        let trigger = match error {
            Error::Interrupted { .. } => Trigger::Interrupted,
            _ => Trigger::PreparationFailed,
        };
        let change = StateChanged::new(TaskState::Preparing, trigger, describe(error))?;
        store.change_state(preparation.task.id, change)?;
    }
    result
}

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
    /// The task was queued, so it was cancelled. Nothing existed in git.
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
/// A queued task has nothing in git, so only its state changes. For a Passed,
/// Failed, or Error task, the worktree is the entry of `git worktree list`
/// that has both the task's branch and the task's stored path; the name of the
/// directory is never used. A worktree with uncommitted changes, untracked
/// files included, is not removed. The untracked copies and links that
/// [`prepare`] recorded are no such change while they are as recorded, and they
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
/// for another operation that changes the repository's metadata. Cancelling a queued task
/// does not take it.
///
/// # Errors
///
/// Returns [`Error::ProjectLock`] if the project lock cannot be taken,
/// [`Error::TaskNotFound`] if there is no such task,
/// [`Error::NotCleanable`] if the task is Preparing, Running, Verifying,
/// or already Cleaned, [`Error::WorktreeDirty`] if the worktree has
/// uncommitted changes, [`Error::RemovePrepared`] if a prepared file cannot be
/// removed, [`Error::BranchNotFound`] if `base` is not a local branch, and
/// [`Error::Git`] if git cannot be run or a git command fails. It also returns
/// the errors of [`EventStore::change_state`].
pub fn clean(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    id: TaskId,
    base: &str,
) -> Result<Cleaned, Error> {
    let task = store.task(id)?;
    let trigger = if task.state == TaskState::Queued {
        Trigger::Cancel
    } else {
        Trigger::Clean
    };
    // Fails for a state that cannot be cleaned, before git is touched.
    StateChanged::new(task.state, trigger, "checking".to_owned()).map_err(|_| {
        Error::NotCleanable {
            id,
            state: task.state,
        }
    })?;

    let _lock;
    let outcome = if task.state == TaskState::Queued {
        Outcome::Cancelled
    } else {
        // Held until the new state is recorded, so that whoever compares the
        // refs under the lock never sees the branch gone and the task not yet
        // Cleaned. Listing the worktrees needs it too: that fails while another
        // operation has half written `.git/worktrees`, just as removing does.
        _lock = ProjectLock::acquire(lock)?;
        let prepared = last_prepared(store, id)?;
        remove_worktree_and_branch(repo, &task, base, prepared.as_ref())?
    };
    let change = StateChanged::new(task.state, trigger, outcome.to_string())?;
    let task = store.change_state(id, change)?;
    Ok(Cleaned { task, outcome })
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
    let base_commit = config::resolve_branch(repo, base)?;
    let branch_commit = branch_commit.ok_or_else(|| Error::BranchNotFound {
        branch: task.branch.clone(),
    })?;
    let merged = git(
        repo,
        &["merge-base", "--is-ancestor", &branch_commit, &base_commit],
    )?
    .is_some();

    let worktree = task.worktree.to_str().ok_or_else(|| Error::NonUtf8Path {
        path: task.worktree.clone(),
    })?;
    let aside = SetAside::new(&task.worktree, untracked_prepared)?;
    if let Err(error) = run_git(repo, &["worktree", "remove", worktree]) {
        aside.restore();
        return Err(error);
    }
    aside.delete();
    if !merged {
        return Ok(Outcome::BranchKept(KeptBecause::Unmerged {
            base: base.to_owned(),
        }));
    }
    let branch_ref = format!("refs/heads/{}", task.branch);
    run_git(repo, &["update-ref", "-d", &branch_ref, &branch_commit])?;
    Ok(Outcome::BranchDeleted)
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
        Err(Error::WorktreeDirty {
            path: worktree.to_path_buf(),
            // A path may contain control characters, even a newline.
            changes: changes
                .iter()
                .map(|record| record.replace(char::is_control, "?"))
                .collect::<Vec<_>>()
                .join("\n"),
        })
    }
}

/// The last record of what [`prepare`] put in the worktree of the task.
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
fn branch_commit(repo: &Path, branch: &str) -> Result<Option<String>, Error> {
    match config::resolve_branch(repo, branch) {
        Ok(commit) => Ok(Some(commit)),
        Err(Error::BranchNotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether `git worktree list` has an entry with the task's branch and the
/// task's stored worktree path.
fn has_worktree(repo: &Path, task: &Task) -> Result<bool, Error> {
    let args = ["worktree", "list", "--porcelain", "-z"];
    let output = run(repo, &args)?;
    if !output.status.success() {
        return Err(failure(&args, &output.stderr));
    }
    let expected_branch = format!("refs/heads/{}", task.branch);
    let wanted = canonical(&task.worktree);
    // In each entry, the `worktree` field comes before the `branch` field.
    let mut listed: Option<PathBuf> = None;
    for field in output.stdout.split(|&byte| byte == 0) {
        if let Some(path) = field.strip_prefix(b"worktree ") {
            listed = Some(canonical(Path::new(OsStr::from_bytes(path))));
        } else if field.strip_prefix(b"branch ") == Some(expected_branch.as_bytes())
            && listed.as_ref() == Some(&wanted)
        {
            return Ok(true);
        }
    }
    Ok(false)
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

/// The working tree that the repository with the Git directory `git_dir` was
/// created with, which git lists first.
pub(crate) fn main_worktree(git_dir: &Path) -> Result<PathBuf, Error> {
    let list = run_git(git_dir, &["worktree", "list", "--porcelain", "-z"])?;
    list.split('\0')
        .next()
        .and_then(|field| field.strip_prefix("worktree "))
        .map(PathBuf::from)
        .ok_or_else(|| Error::Git {
            command: "worktree list".to_owned(),
            detail: "unexpected output".to_owned(),
        })
}

async fn run_steps(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: &Preparation<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<(), Error> {
    let Preparation {
        task, repo, config, ..
    } = *preparation;
    let placed = place_files(repo, &task.worktree, config);
    // Also after a failure, because the entries before it are in place.
    let before = prepared::scan(repo, &task.worktree, config);
    if !(before.copied.is_empty() && before.shared.is_empty()) {
        store.record_prepared(task.id, before.clone())?;
    }
    placed?;
    if let Some(setup) = &config.setup {
        let result = run_setup(supervisor, store, preparation, setup, cancel).await;
        // Setup may fill in a copied file, and that is not the agent's work.
        let after = prepared::scan(repo, &task.worktree, config);
        if after != before {
            store.record_prepared(task.id, after)?;
        }
        result?;
    }
    Ok(())
}

fn place_files(repo: &Path, worktree: &Path, config: &config::Worktree) -> Result<(), Error> {
    for entry in &config.copy {
        copy_file(repo, worktree, entry)?;
    }
    for entry in &config.shared {
        link_directory(repo, worktree, entry)?;
    }
    Ok(())
}

fn copy_file(repo: &Path, worktree: &Path, entry: &Path) -> Result<(), Error> {
    let source = repo.join(entry);
    match fs::metadata(&source) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Error::CopyFileMissing {
                path: entry.to_path_buf(),
            });
        }
        Err(error) => return Err(prepare_error(entry, error)),
    }
    let destination = worktree.join(entry);
    create_parent(&destination)
        .and_then(|()| fs::copy(&source, &destination).map(drop))
        .map_err(|error| prepare_error(entry, error))
}

fn link_directory(repo: &Path, worktree: &Path, entry: &Path) -> Result<(), Error> {
    let target = repo.join(entry);
    let is_dir = match fs::metadata(&target) {
        Ok(metadata) => metadata.is_dir(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(prepare_error(entry, error)),
    };
    if !is_dir {
        return Err(Error::SharedDirMissing {
            path: entry.to_path_buf(),
        });
    }
    let link = worktree.join(entry);
    create_parent(&link)
        .and_then(|()| symlink(&target, &link))
        .map_err(|error| prepare_error(entry, error))
}

fn prepare_error(entry: &Path, source: io::Error) -> Error {
    Error::PrepareWorktree {
        path: entry.to_path_buf(),
        source,
    }
}

fn create_parent(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), |parent| {
        DirBuilder::new().recursive(true).create(parent)
    })
}

async fn run_setup(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: &Preparation<'_>,
    setup: &str,
    cancel: impl Future<Output = ()>,
) -> Result<(), Error> {
    let task = preparation.task;
    let timeout = preparation.config.setup_timeout;
    let mut command = Command::new("/bin/sh");
    command.args(["-c", setup]).current_dir(&task.worktree);
    let trimmer = task_log::redirect(&mut command, preparation.logs, "setup")?;
    preparation.environment.apply(
        &mut command,
        &TaskVariables {
            id: task.id,
            worktree: &task.worktree,
            project: preparation.project,
            branch: &task.branch,
        },
    );
    let spawned = supervisor.spawn_for_task(store, task.id, command).await?;
    let pgid = spawned.pgid;
    let result = tokio::select! {
        // Setup that has exited is judged by its exit code, even if the timeout
        // or a cancel request arrives at the same moment.
        biased;
        exit = spawned.wait() => exit.and_then(|status| {
            if status.success() { Ok(()) } else { Err(Error::SetupFailed { status }) }
        }),
        () = cancel => Err(Error::Interrupted { step: "setup".to_owned() }),
        () = sleep(timeout) => Err(Error::SetupTimedOut { timeout }),
    };
    let stopped = supervisor.stop(pgid).await;
    trimmer.finish().await;
    stopped?;
    result
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::BranchName;
    use crate::Error;
    use crate::task::TaskId;

    #[test]
    fn parse_accepts_a_slashed_name() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let branch = BranchName::parse(repo.path(), "feature/login").unwrap();
        assert_eq!(branch.as_str(), "feature/login");
        assert_eq!(branch.dir_name(), "feature-login");
    }

    #[test]
    fn parse_rejects_names_git_would_not_keep() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        for name in ["-x", "a..b", "@{-1}", "foo.lock", "", "a b"] {
            let error = BranchName::parse(repo.path(), name).unwrap_err();
            assert!(
                matches!(&error, Error::InvalidBranchName { branch } if branch == name),
                "{name:?} gave {error:?}"
            );
        }
    }

    #[test]
    fn the_default_name_uses_the_task_id() {
        let branch = BranchName::for_task(TaskId::new(7).unwrap());
        assert_eq!(branch.as_str(), "nook/7");
        assert_eq!(branch.dir_name(), "nook-7");
    }
}
