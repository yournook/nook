//! Running `worktree.teardown` in a worktree, and then removing it.

use std::fs;
use std::future::pending;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use nook_protocol::limit;
use tokio::process::Command;
use tokio::runtime::Handle;

use super::away;
use super::clean::{cannot_be_read, check_no_changes, not_removed, remove_worktree};
use super::drop_task::short;
use super::protocol::Problems;
use super::rest::{self, Keeper};
use super::submodules;
use super::unsaved::left_commit;
use crate::Error;
use crate::records::config;
use crate::records::store::EventStore;
use crate::records::task::Task;
use crate::records::task_left::{self, remove::NeededBy};
use crate::records::task_log::{self, Step};
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::run::step::{self, End, Surroundings};
use crate::system::environment::Environment;
use crate::system::error::{describe, describe_exit};
use crate::system::files::is_gone;
use crate::system::paths::{NookDir, is_there};
use crate::system::supervisor::Supervisor;
use crate::system::task_dir;

/// Why a worktree stays that the user locked.
pub(super) const IS_LOCKED: &str = "it is locked; unlock it with git worktree unlock";

/// What happens in and around the worktree of a task before it is removed, as the counterpart
/// of the setup in [`prepare`](super::prepare()): the command of the project runs, and what
/// the task left outside of the worktree goes.
pub struct Teardown<'a> {
    pub nook: &'a NookDir,
    pub supervisor: &'a Supervisor,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The command, if the project has one, from the same configuration as `environment`. If
    /// they did not fit together, the command could delete what belongs to somebody else.
    pub config: Option<config::Teardown>,
    /// The environment of the project, with its `[env]` applied.
    pub environment: Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::system::paths::NookDir::task_logs).
    pub logs: PathBuf,
    /// Whether nothing of the task ran when it was looked for before the worktree went. Then nothing
    /// can have started since: only a process of the task starts another one. `false` at first.
    pub is_empty: AtomicBool,
}

/// Runs `teardown` in the worktree of `task` and removes the worktree, also if the teardown
/// fails. Returns why it did not succeed, and what of the worktree could not be deleted, for the
/// reason of the task. What the teardown leaves in the worktree is deleted.
///
/// The processes that the task left are stopped after the command, which may need them, and
/// before the worktree goes, because they could write in it again.
///
/// Without a teardown, this is [`remove_worktree`]. The teardown does not run in a worktree
/// that cannot be removed, because the task then stays and still needs what it deletes.
///
/// `git` is that of the worktree, or `None` if its directory is gone.
///
/// Must be called where it may block, with a Tokio runtime, and by the holder of the
/// [`ProjectLock`](crate::system::lock::ProjectLock).
///
/// # Errors
///
/// Fails if the worktree cannot be removed, as when something other than the paths
/// `untracked_prepared` is not committed. Also fails if the daemon stops meanwhile, or if a commit
/// that somebody made in a submodule during the teardown [may be nowhere else](submodules). The
/// worktree then stays as it is, so the teardown runs again once the worktree can be removed.
pub(super) fn tear_down(
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    git: Option<&TaskGit>,
    untracked_prepared: &[PathBuf],
    teardown: Option<&Teardown<'_>>,
) -> Result<Problems, Error> {
    let worktree = &task.worktree;
    let keeper = teardown.map(|teardown| teardown.keeper(task));
    let history = store.history(task.id)?;
    let placed = history.placed.as_ref();
    let before = placed.map_or_default(|placed| &*placed.in_submodules);
    let remove = || remove_worktree(repo, worktree, git, untracked_prepared, before, keeper);
    let Some(teardown) = teardown else {
        return remove().map(|left| Problems {
            teardown_failure: None,
            left,
        });
    };
    let Some(git) = git else {
        let left = remove()?;
        // It can have run before, if Nook was killed while it removed the worktree.
        let why =
            "the teardown did not run this time, because the directory of the worktree was gone";
        let teardown_failure = teardown.config.as_ref().map(|_| why.to_owned());
        return Ok(Problems {
            teardown_failure,
            left,
        });
    };
    let submodules = check_removable(git, untracked_prepared, before, keeper)?;
    let Some(config) = &teardown.config else {
        teardown.empty(store, task);
        // Somebody can have worked in it meanwhile.
        check_removable(git, untracked_prepared, before, keeper)?;
        let left = away::remove(repo, worktree, teardown.keeper(task), &["--force"])?;
        return Ok(Problems {
            teardown_failure: None,
            left,
        });
    };
    // From here on, nobody but a person can say whether the worktree is still worth something.
    let has_begun = |error| {
        Error::refused(format!(
            "{}; the teardown has begun already, so the worktree may not be as it was",
            describe(&error)
        ))
    };
    let teardown_failure = teardown.run(config, store, task).map_err(has_begun)?;
    teardown.empty(store, task);
    // Everything of the task is committed, so only files that the teardown left are lost. But
    // somebody can have made a commit in a submodule meanwhile, which is on no branch of the
    // repository.
    let check_again = || {
        // Those from before count too, because the teardown can have checked out another commit.
        let mut submodules = submodules;
        // The teardown can also have deleted the whole worktree.
        if !is_gone(worktree).map_err(|why| cannot_be_read(worktree, &why))? {
            submodules.extend(git.submodules()?);
        }
        submodules::check(git, &submodules, before, keeper)
    };
    check_again().map_err(|error| {
        Error::refused(format!(
            "{}; the teardown has run already, and runs again when you clean or drop the task \
             after that; if it changed files that Git does not ignore, a drop commits them to the \
             branch, and a clean refuses",
            describe(&error)
        ))
    })?;
    let left =
        away::remove(repo, worktree, teardown.keeper(task), &["--force"]).map_err(has_begun)?;
    Ok(Problems {
        teardown_failure,
        left,
    })
}

/// Fails if removing the worktree of `git` by force could lose something, or would fail:
///
/// - Something other than the paths `untracked_prepared` is not committed. The user can have
///   changed it since the caller looked.
/// - A commit in a submodule [may be nowhere else](submodules).
/// - The user locked the worktree.
///
/// Returns the paths of the submodules that are filled in, for [`submodules::check`], which also
/// says what `before` and `keeper` are for.
pub(super) fn check_removable(
    git: &TaskGit,
    untracked_prepared: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<Vec<PathBuf>, Error> {
    let prepared = untracked_prepared.iter().cloned().collect();
    check_no_changes(git, &prepared)?;
    let submodules = git.submodules()?;
    check_not_kept(git, &submodules, before, keeper)?;
    Ok(submodules)
}

/// Fails if the worktree of `git` has to stay whatever is not committed in it: it is
/// [locked, or a commit is only there](check_before_commit), or a commit in one of its `submodules`
/// [may be nowhere else](submodules). The parameters are as for [`submodules::check`].
pub(super) fn check_not_kept(
    git: &TaskGit,
    submodules: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    check_before_commit(git)?;
    submodules::check(git, submodules, before, keeper)
}

/// Fails if the user locked the worktree of `git`, or if a commit was [left](left_commit) in it
/// without a branch. Unlike the rest, a commit of what is in the worktree changes nothing about these.
pub(super) fn check_before_commit(git: &TaskGit) -> Result<(), Error> {
    if is_there(&git.git_dir().join("locked"))? {
        let why = not_removed(git.worktree(), IS_LOCKED);
        return Err(Error::refused(why.to_string()));
    }
    if let Some(commit) = left_commit(git)? {
        let why = format!(
            "commit {} was made there without a branch, and no branch has it; keep it with git \
             branch <name> {0}, or say with git reflog expire --expire=now HEAD that you need none",
            short(&commit)
        );
        return Err(Error::refused(
            not_removed(git.worktree(), &why).to_string(),
        ));
    }
    Ok(())
}

impl Teardown<'_> {
    /// Runs the command to its end or its timeout. Returns why it did not succeed, also if it
    /// could not start, as on a full disk.
    ///
    /// If the task has no directory for temporary files, the command gets the `TMPDIR` of the
    /// project, and this returns that too. Only the command can remove what the task made
    /// elsewhere, such as a database, and that matters more than a few temporary files.
    fn run(
        &self,
        config::Teardown { command, timeout }: &config::Teardown,
        store: &mut EventStore,
        task: &Task,
    ) -> Result<Option<String>, Error> {
        let (environment, unprepared) = match task_dir::create(self.nook, self.project, task.id) {
            Ok(temporary) => (self.environment.with_temporary(temporary), None),
            Err(error) => {
                let error = describe(&error);
                let why = format!("the teardown got the TMPDIR of the project: {error}");
                // That of a run has the directory that was just refused.
                (self.environment.without_temporary(), Some(why))
            }
        };
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", command]);
        let logs = task_log::run_dir(&self.logs, task.runs);
        let surroundings = Surroundings {
            task,
            project: self.project,
            environment: &environment,
            logs: &logs,
            check: None,
        };
        let end = Handle::current().block_on(async {
            let command = surroundings.apply(shell, &Step::Teardown.id(), None)?;
            let run = step::run(
                self.supervisor,
                store,
                task.id,
                command,
                *timeout,
                pending(),
            );
            let ended = run.await?;
            ended.stopped?;
            ended.end
        });
        if self.supervisor.is_stopping() {
            return Err(Error::daemon_stopping());
        }
        let failure = match end {
            Ok(End::Exited(status)) if status.success() => None,
            Ok(End::Exited(status)) => Some(format!(
                "the teardown {}, see its log",
                describe_exit(status)
            )),
            // Nobody can interrupt it, so its time is over.
            Ok(End::TimedOut | End::Interrupted | End::Finished) => Some(format!(
                "the teardown did not finish in {}, see its log",
                limit::show(*timeout)
            )),
            Err(error) => Some(format!("the teardown failed: {}", describe(&error))),
        };
        Ok(match (failure, unprepared) {
            (Some(failure), Some(unprepared)) => Some(format!("{failure}; {unprepared}")),
            (failure, unprepared) => failure.or(unprepared),
        })
    }

    /// What takes the files of the worktree of `task` that cannot be deleted.
    pub(super) fn keeper(&self, task: &Task) -> Keeper<'_> {
        Keeper {
            nook: self.nook,
            project: self.project,
            id: task.id,
            runs: task.runs,
            supervisor: self.supervisor,
        }
    }

    /// Makes sure that nothing of `task` runs in its worktree, which goes now, also if something
    /// could not be stopped, because the user is done with the task.
    fn empty(&self, store: &EventStore, task: &Task) {
        let needed_by = task_left::remove::stop_left(self.nook, self.project, store, task);
        let is_empty = needed_by == NeededBy::Nothing;
        self.is_empty.store(is_empty, Ordering::Relaxed);
    }

    /// Removes what is left of `task`, whose worktree is gone: its processes, its temporary
    /// files, unless something [can still need them](task_left::remove::NeededBy), and the note that
    /// its setup has to run again. Does nothing if it is gone too. Returns what Nook has moved out
    /// of the worktree and does not delete, for the user, also if the temporary files stay.
    pub(super) fn remove_rest(&self, store: &EventStore, task: &Task) -> Option<String> {
        // Usually there is none.
        let _ = fs::remove_file(self.nook.setup_again(self.project, task.id));
        let needed_by = if self.is_empty.load(Ordering::Relaxed) {
            NeededBy::Nothing
        } else {
            task_left::remove::stop_left(self.nook, self.project, store, task)
        };
        let kept = task_dir::settle(self.nook, self.project, task.id);
        task_left::remove::remove_temporary(self.nook, self.project, task.id, needed_by);
        rest::kept(&kept)
    }
}

#[cfg(test)]
mod tests;
