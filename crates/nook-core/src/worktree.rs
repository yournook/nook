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

use std::error::Error as _;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, symlink};
use std::path::Path;
use std::process::Stdio;

use tokio::process::Command;

use crate::Error;
use crate::config::{self, Config};
use crate::daemon::Supervisor;
use crate::event::{ProcessGroupStarted, StateChanged};
use crate::git::{git_line, run};
use crate::recovery::boot_id;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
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
/// `repo` is any path inside the repository.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if `base` is not a local branch,
/// [`Error::WorktreeExists`] if anything exists at the worktree path,
/// [`Error::BranchExists`] if the task's branch exists,
/// [`Error::NonUtf8Path`] if the worktree path is not UTF-8,
/// [`Error::CreateWorktreeDir`] if the parent directory cannot be created,
/// and [`Error::Git`] if git cannot be run or `git worktree add` fails.
pub fn create(repo: &Path, task: &Task, base: &str) -> Result<String, Error> {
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

/// Prepares the worktree of `task` after [`create`]: copies the files of
/// `config.copy` from the repository, symlinks the directories of
/// `config.shared` to it, and runs `config.setup` in the worktree with its
/// standard output and error written to `setup.stdout` and `setup.stderr` in
/// `logs`.
///
/// `repo` is the absolute root of the original repository's working tree, so
/// the symlinks do not depend on the working directory. `logs` is the task's
/// log directory, from [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
/// The setup command inherits the environment of this process.
///
/// If a step fails, the task, which must be Preparing, moves to Error with the
/// failure as the reason, and the failure is returned. On success the state
/// does not change; whoever starts the agent records that preparation
/// succeeded.
///
/// # Errors
///
/// Returns [`Error::CopyFileMissing`] and [`Error::SharedDirMissing`] for an
/// entry that is not in the repository, [`Error::PrepareWorktree`] if a file
/// cannot be copied or a link cannot be made, [`Error::OpenTaskLog`] if a log
/// cannot be opened, [`Error::SetupFailed`] if setup does not exit with
/// success, and the errors of starting and recording the process. It also
/// returns the errors of [`EventStore::change_state`].
pub async fn prepare(
    supervisor: &Supervisor,
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    config: &config::Worktree,
    logs: &Path,
) -> Result<(), Error> {
    let result = run_steps(supervisor, store, repo, task, config, logs).await;
    if let Err(error) = &result {
        let change = StateChanged::new(
            TaskState::Preparing,
            Trigger::PreparationFailed,
            describe(error),
        )?;
        store.change_state(task.id, change)?;
    }
    result
}

/// The error and each of its sources, joined with ": ".
fn describe(error: &Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

async fn run_steps(
    supervisor: &Supervisor,
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    config: &config::Worktree,
    logs: &Path,
) -> Result<(), Error> {
    for entry in &config.copy {
        copy_file(repo, &task.worktree, entry)?;
    }
    for entry in &config.shared {
        link_directory(repo, &task.worktree, entry)?;
    }
    if let Some(setup) = &config.setup {
        run_setup(supervisor, store, task, setup, logs).await?;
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
    task: &Task,
    setup: &str,
    logs: &Path,
) -> Result<(), Error> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(logs)
        .map_err(|source| Error::OpenTaskLog {
            path: logs.to_path_buf(),
            source,
        })?;
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", setup])
        .current_dir(&task.worktree)
        .stdout(open_log(&logs.join("setup.stdout"))?)
        .stderr(open_log(&logs.join("setup.stderr"))?);
    // Read before the process starts, so that no process runs unrecorded.
    let boot_id = boot_id().map_err(Error::ReadBootId)?;
    let spawned = supervisor.spawn(command)?;
    store.record_process_group(
        task.id,
        ProcessGroupStarted {
            pgid: spawned.pgid,
            boot_id,
        },
    )?;
    let status = spawned.wait().await?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::SetupFailed { status })
    }
}

/// Opens `path` for writing, owner only, replacing what an earlier run wrote.
fn open_log(path: &Path) -> Result<Stdio, Error> {
    let file: File = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|source| Error::OpenTaskLog {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(file.into())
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
