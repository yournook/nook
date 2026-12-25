//! Running `worktree.teardown` in a worktree, and then removing it.

use std::fs;
use std::future::pending;
use std::path::{Path, PathBuf};

use tokio::process::Command;
use tokio::runtime::Handle;

use super::clean::{check_no_changes, remove_worktree};
use super::remove_listed;
use crate::Error;
use crate::config;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::git::git;
use crate::left;
use crate::limit;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::step::{self, End, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::Task;
use crate::task_dir;
use crate::task_git::{dir_of, gitlinks};
use crate::task_log::{self, Step};

/// What happens in and around the worktree of a task before it is removed, as the counterpart
/// of the setup in [`prepare`](super::prepare()): the command of the project runs, and what
/// the task left outside of the worktree goes.
#[derive(Debug)]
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
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: PathBuf,
}

/// Runs `teardown` in the worktree of `task` and removes the worktree, also if the teardown
/// fails. Returns why it did not succeed, for the reason of the task. What it leaves in the
/// worktree is deleted.
///
/// The processes that the task left are stopped after the command, which may need them, and
/// before the worktree goes, because they could write in it again.
///
/// Without a teardown, this is [`remove_worktree`]. The teardown does not run in a worktree
/// that cannot be removed, because the task then stays and still needs what it deletes.
///
/// Must be called where it may block, with a Tokio runtime, and by the holder of the
/// [`ProjectLock`](crate::lock::ProjectLock).
///
/// # Errors
///
/// Fails if the worktree cannot be removed, as when something other than the paths
/// `untracked_prepared` is not committed. Also fails if the daemon stops meanwhile. The
/// worktree then stays, so the teardown runs again the next time.
pub(super) fn tear_down(
    store: &mut EventStore,
    repo: &Path,
    task: &Task,
    untracked_prepared: &[PathBuf],
    teardown: Option<&Teardown<'_>>,
) -> Result<Option<String>, Error> {
    let worktree = &task.worktree;
    let Some(teardown) = teardown else {
        remove_worktree(repo, worktree, untracked_prepared)?;
        return Ok(None);
    };
    if !worktree.exists() {
        remove_worktree(repo, worktree, untracked_prepared)?;
        let why = "the teardown did not run, because the directory of the worktree was gone";
        return Ok(teardown.config.as_ref().map(|_| why.to_owned()));
    }
    check_removable(worktree, untracked_prepared)?;
    let Some(config) = &teardown.config else {
        teardown.empty(store, task);
        remove_worktree(repo, worktree, untracked_prepared)?;
        return Ok(None);
    };
    let failure = teardown.run(config, store, task)?;
    teardown.empty(store, task);
    // Everything of the task is committed, so only what the teardown left is lost.
    remove_listed(repo, &["--force"], worktree)?;
    Ok(failure)
}

/// Fails if removing `worktree` by force could lose something, or would fail:
///
/// - Something other than the paths `untracked_prepared` is not committed. The user can have
///   changed it since the caller looked.
/// - A submodule was filled in. Its commits may be nowhere else.
/// - The user locked the worktree.
fn check_removable(worktree: &Path, untracked_prepared: &[PathBuf]) -> Result<(), Error> {
    check_no_changes(worktree, &untracked_prepared.iter().cloned().collect())?;
    let refused = |why: &str| {
        Err(Error::other(format!(
            "the worktree {} was not removed, because {why}",
            worktree.display()
        )))
    };
    let git_dir = dir_of(worktree, "--git-dir")?;
    if git_dir.join("locked").exists() {
        return refused("it is locked; unlock it with git worktree unlock");
    }
    let files = git(worktree, ["ls-files", "--stage", "-z"]).text()?;
    let is_filled_in = gitlinks(&files).any(|(path, _)| worktree.join(path).join(".git").exists());
    if is_filled_in || git_dir.join("modules").exists() {
        return refused(
            "it has submodules, whose commits would be lost; if you do not need them, remove it \
             with git worktree remove --force, without the teardown",
        );
    }
    Ok(())
}

impl Teardown<'_> {
    /// Runs the command to its end or its timeout. Returns why it did not succeed, also if it
    /// could not start, as on a full disk.
    fn run(
        &self,
        config::Teardown { command, timeout }: &config::Teardown,
        store: &mut EventStore,
        task: &Task,
    ) -> Result<Option<String>, Error> {
        let failed = |error: &Error| format!("the teardown failed: {}", describe(error));
        let temporary = match task_dir::create(self.nook, self.project, task.id) {
            Ok(temporary) => temporary,
            Err(error) => return Ok(Some(failed(&error))),
        };
        let environment = self.environment.with_temporary(temporary);
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", command]);
        let logs = task_log::run_dir(&self.logs, task.runs);
        let surroundings = Surroundings {
            task,
            project: self.project,
            environment: &environment,
            logs: &logs,
            check: None,
            is_trial: false,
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
        Ok(match end {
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
            Err(error) => Some(failed(&error)),
        })
    }

    /// Makes sure that nothing of `task` runs in its worktree, which goes now.
    fn empty(&self, store: &EventStore, task: &Task) {
        self.stop_left(store, task);
        Handle::current().block_on(left::stop::log_who_works_in(task));
    }

    /// Stops the processes that `task` left. If that fails, the worktree goes all the same,
    /// because the user is done with the task.
    fn stop_left(&self, store: &EventStore, task: &Task) {
        let temporary = self.nook.task_tmp(self.project, task.id);
        let stopped = Handle::current().block_on(left::stop::stop(store, task, &temporary));
        if let Err(error) = stopped {
            tracing::warn!(
                error = describe(&error),
                "a task that ends left something running"
            );
        }
    }

    /// Removes what is left of `task`, whose worktree is gone: its processes, its temporary
    /// files, and the note that its setup has to run again. Does nothing if it is gone too.
    pub(super) fn remove_rest(&self, store: &EventStore, task: &Task) {
        self.stop_left(store, task);
        match task_dir::remove(self.nook, self.project, task.id) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                task = %task.id,
                "kept the temporary files of the task, because they lack its mark"
            ),
            Err(error) => tracing::warn!(error = describe(&error), "temporary files are left"),
        }
        // Usually there is none.
        let _ = fs::remove_file(self.nook.setup_again(self.project, task.id));
    }
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::*;

    #[test]
    fn a_worktree_with_an_uncommitted_change_cannot_be_removed() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "x\n");
        repo.commit("initial commit");
        let check = || check_removable(repo.path(), &[PathBuf::from(".env")]);
        repo.write(".env", "TOKEN=1\n");
        check().unwrap();

        repo.write("new", "x\n");
        let error = check().unwrap_err().to_string();
        assert!(error.contains("uncommitted changes"), "{error}");
        assert!(error.contains("?? new"), "{error}");
        assert!(!error.contains(".env"), "{error}");
    }
}
