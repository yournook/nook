use std::fs;
use std::future::pending;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nook_protocol::limit;
use tokio::process::Command;
use tokio::runtime::Handle;

use super::clean::{cannot_be_read, check_no_changes, not_removed, remove_worktree};
use super::drop_task::short;
use super::late;
use super::making::FILES_LIMIT;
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
use crate::repository::task_git::ignored::Ignored;
use crate::run::step::{self, End, Surroundings};
use crate::system::environment::Environment;
use crate::system::error::{describe, describe_exit};
use crate::system::files::is_gone;
use crate::system::paths::{NookDir, is_there};
use crate::system::supervisor::Supervisor;
use crate::system::task_dir;

pub(super) const IS_LOCKED: &str = "it is locked; unlock it with git worktree unlock";

/// Before a worktree is removed, the command of the project runs, and what the task left outside of
/// the worktree goes.
pub struct Teardown<'a> {
    pub nook: &'a NookDir,
    pub supervisor: &'a Supervisor,
    pub project: &'a ProjectName,
    /// The command is from the same configuration as `environment`. If they did not fit together,
    /// it could delete what belongs to somebody else.
    pub config: Option<config::Teardown>,
    /// With the `[env]` of the project applied.
    pub environment: Environment,
    pub logs: PathBuf,
    /// Whether nothing of the task ran when it was looked for before the worktree went. Then
    /// nothing can have started since: only a process of the task starts another one.
    pub is_empty: AtomicBool,
}

/// Returns why the teardown did not succeed, and what of the worktree could not be deleted, for the
/// reason of the task.
///
/// The processes that the task left are stopped after the command, which may need them, and before
/// the worktree goes, because they could write in it again. The teardown does not run in a worktree
/// that cannot be removed, because the task then stays and still needs what it deletes.
///
/// `git` is `None` if the directory of the worktree is gone. Must be called where it may block,
/// with a Tokio runtime, and by the holder of the
/// [`ProjectLock`](crate::system::lock::ProjectLock).
pub(super) fn tear_down(
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    git: Option<&Arc<TaskGit>>,
    untracked_prepared: &[PathBuf],
    teardown: Option<&Teardown<'_>>,
) -> Result<Problems, Error> {
    let worktree = &task.worktree;
    let keeper = teardown.map(|teardown| teardown.keeper(task));
    let history = Arc::new(store.history(task.id)?);
    let placed = history.placed.as_ref();
    let before = placed.map_or_default(|placed| &*placed.in_submodules);
    // Without the directory, nothing is committed anymore.
    let earlier = git.map(|_| history.ignored_before(task)).transpose()?;
    let earlier = earlier.unwrap_or_default();
    let remove = || {
        let git = git.map(|git| &**git);
        let ours = (untracked_prepared, &earlier);
        remove_worktree(repo, worktree, git, ours, before, keeper)
    };
    let Some(teardown) = teardown else {
        return remove().map(|left| Problems {
            left,
            ..Problems::default()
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
            ..Problems::default()
        });
    };
    let keeper = teardown.keeper(task);
    let unclear = |error| {
        let error = describe(&error);
        not_removed(
            worktree,
            &format!("nobody can tell what Git ignores in it: {error}"),
        )
    };
    let what = format!("list what it ignores in {}", worktree.display());
    let reading = Arc::clone(git);
    let ignored = keeper.finish_git(store, FILES_LIMIT, &what, move || reading.ignored());
    let ignored = Arc::new(ignored.map_err(unclear)?.and(earlier));
    let ours = (untracked_prepared, &*ignored);
    let known = late::Before {
        history: &history,
        ignored: &ignored,
    };
    let submodules = check_removable(git, ours, before, Some(keeper))?;
    let Some(config) = &teardown.config else {
        teardown.empty(store, task);
        // Somebody can have worked in it meanwhile.
        check_removable(git, ours, before, Some(keeper))?;
        let (left, kept) = late::remove(store, repo, task, git, known, keeper, None)?;
        return Ok(Problems {
            teardown_failure: None,
            left,
            kept: kept.into_iter().collect(),
        });
    };
    // The next daemon has to know it too, if this one is killed during the teardown.
    let noted = ignored.write(&store.ignored_at(task.id));
    noted.map_err(unclear)?;
    // From here on, nobody but a person can say whether the worktree is still worth something.
    let has_begun = |error| {
        Error::refused(format!(
            "{}; the teardown has begun already, so the worktree may not be as it was",
            describe(&error)
        ))
    };
    let teardown_failure = teardown.run(config, store, task).map_err(has_begun)?;
    // Otherwise a person would go on with the task without knowing what may still run.
    let with_failure = |error: Error| match &teardown_failure {
        Some(failure) => error.reworded(format!("{}; {failure}", describe(&error))),
        None => error,
    };
    teardown.empty(store, task);
    // Everything from before is committed. But the teardown, or somebody else meanwhile, can have
    // changed something, and can have made a commit.
    let check_again = || {
        // Those from before count too, because the teardown can have checked out another commit.
        let mut submodules = submodules;
        // The teardown can also have deleted the whole worktree.
        let is_gone = is_gone(worktree).map_err(|why| cannot_be_read(worktree, &why))?;
        if !is_gone {
            submodules.extend(git.submodules()?);
            check_before_commit(git)?;
        }
        submodules::check(git, &submodules, before, Some(keeper))?;
        if is_gone {
            return Ok(None);
        }
        late::keep(store, task.id, git, known, keeper, None)
    };
    let has_run = |error| {
        with_failure(Error::refused(format!(
            "{}; the teardown has run already, and runs again when you clean or drop the task \
             after that; if it changed files that Git does not ignore, a drop commits them to the \
             branch, and a clean refuses",
            describe(&error)
        )))
    };
    let first = check_again().map_err(has_run)?;
    let (left, last) =
        late::remove(store, repo, task, git, known, keeper, first.as_ref()).map_err(has_run)?;
    Ok(Problems {
        teardown_failure,
        left,
        kept: first.into_iter().chain(last).collect(),
    })
}

/// Whatever the teardown does, it does again with each try. So nobody would get out of an error
/// that it causes without knowing how.
pub(super) fn or_change_the_teardown(error: Error, store: &EventStore, task: &Task) -> Error {
    let has_torn_down = || store.history(task.id).is_ok_and(|it| it.teardowns > 0);
    let is_about_the_worktree = matches!(error, Error::Refused { .. } | Error::Other { .. });
    if !is_about_the_worktree || !is_there(&task.worktree).unwrap_or(true) || !has_torn_down() {
        return error;
    }
    error.reworded(format!(
        "{}; if the teardown causes this, change `teardown` of [worktree] in nook.toml, or delete \
         the directory {} if you need nothing in it, and then clean or drop the task again",
        describe(&error),
        task.worktree.display()
    ))
}

/// Fails if removing the worktree by force could lose something, or would fail: something other
/// than the paths `untracked_prepared` and what was `ignored` before is not committed, a commit in
/// a submodule [may be nowhere else](submodules), or the user locked the worktree.
///
/// Returns the paths of the submodules that are filled in, for [`submodules::check`].
pub(super) fn check_removable(
    git: &TaskGit,
    (untracked_prepared, ignored): (&[PathBuf], &Ignored),
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<Vec<PathBuf>, Error> {
    let prepared = untracked_prepared.iter().cloned().collect();
    check_no_changes(git, &prepared, ignored)?;
    let submodules = git.submodules()?;
    check_not_kept(git, &submodules, before, keeper)?;
    Ok(submodules)
}

/// Fails if the worktree of `git` has to stay whatever is not committed in it. The parameters are
/// as for [`submodules::check`].
pub(super) fn check_not_kept(
    git: &TaskGit,
    submodules: &[PathBuf],
    before: &[String],
    keeper: Option<Keeper<'_>>,
) -> Result<(), Error> {
    check_before_commit(git)?;
    submodules::check(git, submodules, before, keeper)
}

/// Fails if the user locked the worktree, or if a commit was [left](left_commit) in it without a
/// branch. A commit of what is in the worktree changes nothing about these.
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
    /// Returns why the command did not succeed.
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

    pub(super) fn keeper(&self, task: &Task) -> Keeper<'_> {
        Keeper {
            nook: self.nook,
            project: self.project,
            id: task.id,
            runs: task.runs,
            supervisor: self.supervisor,
        }
    }

    /// The worktree goes also if a process in it could not be stopped, because the user is done
    /// with the task.
    fn empty(&self, store: &EventStore, task: &Task) {
        let needed_by = task_left::remove::stop_left(self.nook, self.project, store, task);
        let is_empty = needed_by == NeededBy::Nothing;
        self.is_empty.store(is_empty, Ordering::Relaxed);
    }

    /// The temporary files stay if something [can still need them](task_left::remove::NeededBy).
    /// Returns what nook has moved out of the worktree and does not delete, for the user.
    pub(super) fn remove_rest(&self, store: &EventStore, task: &Task) -> Option<String> {
        // Usually there is none.
        let _ = fs::remove_file(self.nook.setup_again(self.project, task.id));
        let _ = fs::remove_file(self.nook.files_left(self.project, task.id));
        let _ = fs::remove_file(store.ignored_at(task.id));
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
