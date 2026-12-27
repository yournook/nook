//! Preparing a worktree: copying files, linking directories, and running
//! `worktree.setup`.

use std::collections::HashSet;
use std::fs::{self, DirBuilder};
use std::future::ready;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::Command;
use tokio::task::spawn_blocking;

use super::submodules::Seen;
use super::tracked::{Tracked, named};
use crate::Error;
use crate::config;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::{StateChanged, WorktreePrepared};
use crate::paths::NookDir;
use crate::prepared::{self, made};
use crate::project::ProjectName;
use crate::retry_stop::with_daemon::{lasting, settle};
use crate::step::{self, End, Ended, Surroundings};
use crate::stop;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
use crate::transition::Trigger;

/// One preparation of a worktree.
#[derive(Debug, Clone, Copy)]
pub struct Preparation<'a> {
    pub nook: &'a NookDir,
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
    /// Whether an agent has run in the worktree already, so that its work can be there.
    pub has_run: bool,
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
/// runs and again after it if setup changed them. What setup made and Git does not ignore is
/// recorded then too, because it is no part of the change of the task. So are the commits that it
/// brought into the submodules and that no remote is known to have, unless an agent has run.
///
/// After an earlier preparation that did not finish, everything is done again,
/// and setup runs from the start. A copy that was edited since is kept, and so is a
/// link that is there already. What an agent or a person has added since is not taken for
/// something that setup made.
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
    let mut cancel = pin!(lasting(cancel));
    let result = run_steps(supervisor, store, &preparation, cancel.as_mut()).await;
    if let Err(error) = &result {
        let trigger = match error {
            Error::Interrupted { .. } => Trigger::Interrupted,
            _ => Trigger::PreparationFailed,
        };
        let change = StateChanged::new(TaskState::Preparing, trigger, describe(error))?;
        settle(supervisor, store, preparation.task.id, &change, cancel).await;
        store.change_state(preparation.task.id, change)?;
    }
    result
}

/// Runs only the setup of a worktree again that was prepared before, because output that the
/// setup may have made was removed. The copies and links stay as they are. The state of the
/// task does not change, also if this fails.
///
/// The setup is that of `preparation`, with which the worktree was prepared, because the branch
/// may lack what a later one needs. If it fails or takes too long, that of `now`, which a new
/// task would get, runs after it, unless it is the same one with no more time. The log has the
/// output of both. If anything else goes wrong, or `cancel` completes, nothing more starts.
///
/// Nothing more starts either if tracked files changed while a setup ran that failed. They stay
/// as they are, because Nook cannot know who changed them. `git` is that of the worktree, from
/// [`TaskGit::reopen`], which has compared what the agent can change.
///
/// # Errors
///
/// Fails as [`prepare`] does. If both setups ran, the error names what became of each. If tracked
/// files changed, it names them.
pub(crate) async fn set_up_again(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: Preparation<'_>,
    git: &Arc<TaskGit>,
    now: &config::Worktree,
    cancel: impl Future<Output = ()>,
) -> Result<(), Error> {
    let mut cancel = pin!(cancel);
    let recorded = preparation.config;
    let first = run_again(supervisor, store, preparation, git, None, cancel.as_mut()).await?;
    let SetupEnd::Failed(first) = first else {
        return Ok(());
    };
    let is_same = now.setup == recorded.setup && now.setup_timeout <= recorded.setup_timeout;
    if now.setup.is_none() || is_same {
        return Err(Error::other(first));
    }
    // The project can have been stopped while the first one ran.
    stop::wait_until_started(supervisor, store, "the setup", cancel.as_mut()).await?;
    tokio::select! {
        biased;
        // It can have come after the first one had ended.
        () = cancel.as_mut() => return Err(interrupted()),
        () = ready(()) => {}
    }
    tracing::info!(task = %preparation.task.id, first, "trying the setup of a new task");
    let config = config::Worktree {
        setup: now.setup.clone(),
        setup_timeout: now.setup_timeout,
        ..recorded.clone()
    };
    // What the first one made is recorded by now, so it is not taken for somebody's work.
    let placed = store.history(preparation.task.id)?.placed;
    let preparation = Preparation {
        config: &config,
        earlier: placed.as_ref(),
        ..preparation
    };
    let line = format!("{first}; what follows is the setup that a new task gets now");
    let second = run_again(supervisor, store, preparation, git, Some(&line), cancel);
    let second = match second.await {
        Ok(SetupEnd::Succeeded) => return Ok(()),
        Ok(SetupEnd::Failed(second)) => second,
        Err(error @ Error::Interrupted { .. }) => return Err(error),
        Err(error) => describe(&error),
    };
    Err(Error::other(format!(
        "neither setup succeeded: with the one that prepared the worktree, {first}; with the one \
         that a new task gets now, {second}"
    )))
}

/// Runs the setup of `preparation` in a worktree that has its copies and links. With a `line`,
/// the log keeps what the setup before this one wrote. If it fails and tracked files changed
/// meanwhile, this is an error that names them.
async fn run_again(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: Preparation<'_>,
    git: &Arc<TaskGit>,
    line: Option<&str>,
    cancel: impl Future<Output = ()>,
) -> Result<SetupEnd, Error> {
    let Preparation {
        task, repo, config, ..
    } = preparation;
    let kept = preparation
        .earlier
        .map_or_default(|earlier| prepared::kept(earlier, &task.worktree, config));
    let before = prepared::scan(repo, &task.worktree, config, &kept);
    let there = (&kept, before);
    let tracked = Tracked::look(git).await?;
    let ended = set_up(supervisor, store, &preparation, there, line, cancel).await?;
    if let SetupEnd::Failed(why) = &ended {
        let later = Tracked::look(git).await;
        let later = later.map_err(|error| Error::other(format!("{why}; {}", describe(&error))))?;
        let changed = tracked.changed_until(&later);
        if !changed.is_empty() {
            return Err(Error::other(format!(
                "{why}; files that Git tracks changed while it ran, so put them back by hand \
                 before you retry or drop the task: {}",
                named(&changed)
            )));
        }
    }
    Ok(ended)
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
    let kept = preparation
        .earlier
        .map_or_default(|earlier| prepared::kept(earlier, &task.worktree, config));
    let placed = place_files(repo, &task.worktree, config, &kept);
    // Also after a failure, because the entries before it are in place.
    let before = prepared::scan(repo, &task.worktree, config, &kept);
    if !(before.copied.is_empty() && before.shared.is_empty()) {
        store.record_prepared(task.id, before.clone())?;
    }
    placed?;
    let there = (&kept, before);
    match set_up(supervisor, store, preparation, there, None, cancel).await? {
        SetupEnd::Succeeded => Ok(()),
        SetupEnd::Failed(why) => Err(Error::other(why)),
    }
}

/// How a setup ended by itself or at its timeout, with nothing left of its process group. After
/// everything else, which is an error, no other setup may start.
#[derive(Debug, PartialEq, Eq)]
enum SetupEnd {
    Succeeded,
    /// Why it did not succeed.
    Failed(String),
}

/// Runs the setup, if there is one, and records what it made. `kept` and `before` are what is
/// in place already. With a `line`, it goes on in the log of the setup before it.
async fn set_up(
    supervisor: &Supervisor,
    store: &mut EventStore,
    preparation: &Preparation<'_>,
    (kept, before): (&WorktreePrepared, WorktreePrepared),
    line: Option<&str>,
    cancel: impl Future<Output = ()>,
) -> Result<SetupEnd, Error> {
    let Preparation {
        task, repo, config, ..
    } = *preparation;
    let Some(setup) = &config.setup else {
        return Ok(SetupEnd::Succeeded);
    };
    let others = made_by_others(preparation, &before).await?;
    let there = see_submodules(preparation).await;
    let run = run_setup(supervisor, store, preparation, (setup, line), cancel);
    // It is large, and everything that waits for this would have it in its own future.
    let ended = Box::pin(run).await;
    // Setup may fill in a copied file, and that is not the agent's work.
    let mut after = prepared::scan(repo, &task.worktree, config, kept);
    // What was there before can have the work of a person, who tries it again after a failure.
    if let (Some(there), Some(now)) = (there, see_submodules(preparation).await) {
        after.in_submodules.extend(now.brought_since(&there));
    }
    let worktree = task.worktree.clone();
    // Also after a setup that failed, so that the worktree can be removed.
    let found = spawn_blocking(move || made::find(&worktree, &others))
        .await
        .expect("looking for files does not panic")
        .map(|made| after.made = Some(made));
    let recorded = if after == before {
        Ok(())
    } else {
        store.record_prepared(task.id, after)
    };
    // The end of the setup says more than what failed after it.
    match (ended?, recorded.and(found)) {
        (SetupEnd::Failed(why), Err(error)) => {
            Err(Error::other(format!("{why}; {}", describe(&error))))
        }
        (ended, noted) => noted.map(|()| ended),
    }
}

/// The untracked paths that are in the worktree before setup runs and that setup did not
/// make: what nook placed there, of which `before` is the record, and the work of an agent or
/// a person. There is no such work if no agent has run and no setup has ended. What is there
/// then is from a setup that was cut short together with the daemon.
async fn made_by_others(
    preparation: &Preparation<'_>,
    before: &WorktreePrepared,
) -> Result<HashSet<PathBuf>, Error> {
    let worktree = &preparation.task.worktree;
    let mut others: HashSet<PathBuf> = prepared::paths(preparation.config).collect();
    others.extend(before.copied.iter().map(|file| file.path.clone()));
    others.extend(before.shared.iter().map(|link| link.path.clone()));
    if preparation.has_run || before.made.is_some() {
        let (before, worktree) = (before.clone(), worktree.clone());
        let look = move || {
            let ours = prepared::unchanged(&before, &worktree);
            let there = made::untracked(&worktree)?.into_iter().map(PathBuf::from);
            Ok::<Vec<_>, Error>(there.filter(|path| !made::is_below(&ours, path)).collect())
        };
        let there = spawn_blocking(look).await;
        others.extend(there.expect("looking for files does not panic")?);
    }
    Ok(others)
}

/// What the submodules of the worktree of `preparation` have now. `None` if an agent has run in it,
/// because it can have made that, or if nobody can tell. Then nothing is known to be from the
/// setup, and the worktree stays later if a commit in there is nowhere else.
async fn see_submodules(preparation: &Preparation<'_>) -> Option<Seen> {
    if preparation.has_run {
        return None;
    }
    let worktree = preparation.task.worktree.clone();
    // Listing the submodules needs none, so Git never writes it.
    let index = preparation.logs.join("submodules.index");
    let nook = preparation.nook.clone();
    spawn_blocking(move || Seen::now(&nook, &worktree, index))
        .await
        .expect("looking into submodules does not panic")
        .inspect_err(|error| {
            let error = describe(error);
            tracing::warn!(error, "could not look into the submodules");
        })
        .ok()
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
    (setup, line): (&str, Option<&str>),
    cancel: impl Future<Output = ()>,
) -> Result<SetupEnd, Error> {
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
    let command = match line {
        None => surroundings.apply(command, "setup", None),
        Some(line) => surroundings.apply_after(line, command, "setup"),
    }?;
    let ended = step::run(supervisor, store, task.id, command, timeout, cancel).await?;
    judge(ended, timeout)
}

/// What the end of a setup with this `timeout` means.
fn judge(ended: Ended, timeout: Duration) -> Result<SetupEnd, Error> {
    ended.stopped?;
    let why = match ended.end? {
        End::Exited(status) if status.success() => return Ok(SetupEnd::Succeeded),
        End::Exited(status) => format!("setup {}", describe_exit(status)),
        End::TimedOut => format!("setup timed out after {timeout:?}"),
        End::Interrupted | End::Finished => return Err(interrupted()),
    };
    if ended.daemon_stopping {
        // The shutdown can have ended it, so this says nothing about the setup.
        return Err(Error::other(why));
    }
    Ok(SetupEnd::Failed(why))
}

fn interrupted() -> Error {
    Error::Interrupted {
        step: "setup".to_owned(),
    }
}

#[cfg(test)]
mod tests;
