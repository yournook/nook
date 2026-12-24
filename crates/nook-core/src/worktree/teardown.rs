//! Running `worktree.teardown` in a worktree, and then removing it.

use std::future::pending;
use std::path::{Path, PathBuf};

use tokio::process::Command;
use tokio::runtime::Handle;

use super::clean::{check_no_changes, remove_worktree};
use crate::Error;
use crate::config;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::git::git;
use crate::limit;
use crate::project::ProjectName;
use crate::step::{self, End, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::Task;
use crate::task_git::{dir_of, gitlinks};
use crate::task_log::{self, Step};

/// What runs in the worktree of a task before it is removed, as the counterpart of the
/// setup in [`prepare`](super::prepare()).
#[derive(Debug)]
pub struct Teardown<'a> {
    pub supervisor: &'a Supervisor,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The command, from the same configuration as `environment`. If they did not fit
    /// together, the command could delete what belongs to somebody else.
    pub config: config::Teardown,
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
        return Ok(Some(why.to_owned()));
    }
    check_removable(worktree, untracked_prepared)?;
    let failure = teardown.run(store, task)?;
    let name = worktree
        .to_str()
        .ok_or_else(|| Error::non_utf8_path(worktree))?;
    // Everything of the task is committed, so only what the teardown left is lost.
    git(repo, ["worktree", "remove", "--force", name]).run()?;
    Ok(failure)
}

/// Fails if removing `worktree` by force could lose something, or would fail:
///
/// - Something other than the paths `untracked_prepared` is not committed. The user can have
///   changed it since the caller looked.
/// - A submodule was filled in. Its commits may be nowhere else.
/// - The user locked the worktree.
fn check_removable(worktree: &Path, untracked_prepared: &[PathBuf]) -> Result<(), Error> {
    check_no_changes(worktree, |path| {
        untracked_prepared.iter().any(|ours| ours == path)
    })?;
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
    /// Runs the command to its end or its timeout. Returns why it did not succeed.
    fn run(&self, store: &mut EventStore, task: &Task) -> Result<Option<String>, Error> {
        let config::Teardown { command, timeout } = &self.config;
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", command]);
        let logs = task_log::run_dir(&self.logs, task.runs);
        let surroundings = Surroundings {
            task,
            project: self.project,
            environment: &self.environment,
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
            Err(error) => Some(format!("the teardown failed: {}", describe(&error))),
        })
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
