//! Preparing a worktree: copying files, linking directories, and running
//! `worktree.setup`.

use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::symlink;
use std::path::Path;

use tokio::process::Command;

use crate::Error;
use crate::config;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::{StateChanged, WorktreePrepared};
use crate::prepared;
use crate::project::ProjectName;
use crate::step::{self, End, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

/// One preparation of a worktree.
#[derive(Debug, Clone, Copy)]
pub struct Preparation<'a> {
    /// The task, which must be Preparing and have the worktree that [`create`](super::create)
    /// made.
    pub task: &'a Task,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The absolute root of the original repository's working tree, so that the
    /// symlinks do not depend on the working directory.
    pub repo: &'a Path,
    /// What to prepare.
    pub config: &'a config::Worktree,
    /// What an earlier preparation that did not finish put in the worktree, or
    /// `None` for a new worktree.
    pub earlier: Option<&'a WorktreePrepared>,
    /// The environment of the project, with its `[env]` applied.
    pub environment: &'a Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
}

/// Prepares the worktree of a task after [`create`](super::create): copies the files of
/// `worktree.copy` from the repository, symlinks the directories of
/// `worktree.shared` to it, and runs `worktree.setup` in the worktree with the
/// same environment as the agent and the checks. The output of setup goes to
/// `setup.stdout` and `setup.stderr` in the log directory.
///
/// The copies and links are recorded in `store` for [`clean`](super::clean()), before setup
/// runs and again after it if setup changed them.
///
/// After an earlier preparation that did not finish, everything is done again,
/// and setup runs from the start. A copy that was edited since is kept, and so is a
/// link that is there already.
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
/// Returns [`Error::Interrupted`] if `cancel` stopped it. Also fails if an entry is not
/// in the repository, if a file cannot be copied or a link cannot be made, if a log
/// cannot be opened, if setup does not exit with success or takes too long, and if the
/// process cannot be started, recorded, or stopped. Also fails as
/// [`EventStore::change_state`] does.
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

async fn run_steps(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: &Preparation<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<(), Error> {
    let Preparation {
        task, repo, config, ..
    } = *preparation;
    let kept = preparation.earlier.map_or_else(
        || WorktreePrepared {
            copied: Vec::new(),
            shared: Vec::new(),
        },
        |earlier| prepared::kept(earlier, &task.worktree, config),
    );
    let placed = place_files(repo, &task.worktree, config, &kept);
    // Also after a failure, because the entries before it are in place.
    let before = prepared::scan(repo, &task.worktree, config, &kept);
    if !(before.copied.is_empty() && before.shared.is_empty()) {
        store.record_prepared(task.id, before.clone())?;
    }
    placed?;
    if let Some(setup) = &config.setup {
        let result = run_setup(supervisor, store, preparation, setup, cancel).await;
        // Setup may fill in a copied file, and that is not the agent's work.
        let after = prepared::scan(repo, &task.worktree, config, &kept);
        if after != before {
            store.record_prepared(task.id, after)?;
        }
        result?;
    }
    Ok(())
}

/// Copies and links into `worktree` what `config` says, except for the copies in `kept`.
pub(crate) fn place_files(
    repo: &Path,
    worktree: &Path,
    config: &config::Worktree,
    kept: &WorktreePrepared,
) -> Result<(), Error> {
    for entry in &config.copy {
        if !prepared::is_kept(kept, entry) {
            copy_file(repo, worktree, entry)?;
        }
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
            return Err(Error::other(format!(
                "{} is listed in worktree.copy of nook.toml or ~/.nook/nook.toml but is missing \
                 from the repository",
                entry.display()
            )));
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
        return Err(Error::other(format!(
            "{} is listed in worktree.shared of nook.toml or ~/.nook/nook.toml but is not a \
             directory in the repository",
            entry.display()
        )));
    }
    let link = worktree.join(entry);
    if prepared::is_link_to(&link, &target) {
        return Ok(());
    }
    create_parent(&link)
        .and_then(|()| symlink(&target, &link))
        .map_err(|error| prepare_error(entry, error))
}

fn prepare_error(entry: &Path, source: io::Error) -> Error {
    Error::failed(
        format!("could not prepare {} in the worktree", entry.display()),
        source,
    )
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
    command.args(["-c", setup]);
    let surroundings = Surroundings {
        task,
        project: preparation.project,
        environment: preparation.environment,
        logs: preparation.logs,
        check: None,
        is_trial: false,
    };
    let command = surroundings.apply(command, "setup", None)?;
    let ended = step::run(supervisor, store, task.id, command, timeout, cancel).await?;
    ended.stopped?;
    match ended.end? {
        End::Exited(status) if status.success() => Ok(()),
        End::Exited(status) => Err(Error::other(format!("setup {}", describe_exit(status)))),
        End::Interrupted | End::Finished => Err(Error::Interrupted {
            step: "setup".to_owned(),
        }),
        End::TimedOut => Err(Error::other(format!("setup timed out after {timeout:?}"))),
    }
}
