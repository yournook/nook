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

    /// Makes sure that nothing of `task` runs in its worktree, which goes now.
    fn empty(&self, store: &EventStore, task: &Task) {
        self.stop_left(store, task);
        Handle::current().block_on(left::stop::log_who_works_in(task));
    }

    /// Stops the processes that `task` left, and returns whether nothing of it runs any more. If
    /// that fails, the worktree goes all the same, because the user is done with the task.
    fn stop_left(&self, store: &EventStore, task: &Task) -> bool {
        let temporary = self.nook.task_tmp(self.project, task.id);
        match Handle::current().block_on(left::stop::stop(store, task, &temporary)) {
            Ok(going_on) => going_on.is_empty(),
            Err(error) => {
                tracing::warn!(
                    error = describe(&error),
                    "a task that ends left something running"
                );
                false
            }
        }
    }

    /// Removes what is left of `task`, whose worktree is gone: its processes, its temporary
    /// files, and the note that its setup has to run again. Does nothing if it is gone too.
    ///
    /// The temporary files stay while a process of the task goes on, or may do so. A server
    /// that everything of the user shares, such as that of sccache, has their directory as its
    /// `TMPDIR`, and without it, every later build through that server would fail. The mark
    /// stays with them, so that they can be removed later.
    pub(super) fn remove_rest(&self, store: &EventStore, task: &Task) {
        // Usually there is none.
        let _ = fs::remove_file(self.nook.setup_again(self.project, task.id));
        if !self.stop_left(store, task) {
            tracing::info!(
                task = %task.id,
                dir = %self.nook.task_tmp(self.project, task.id).display(),
                "kept the temporary files of the task, because a process that it started goes on \
                 and may need them"
            );
            return;
        }
        match task_dir::remove(self.nook, self.project, task.id) {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                task = %task.id,
                "kept the temporary files of the task, because they lack its mark"
            ),
            Err(error) => tracing::warn!(error = describe(&error), "temporary files are left"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    use nook_test_support::{TempHome, TestRepo};
    use tokio::task::spawn_blocking;

    use super::*;
    use crate::logging::logged;
    use crate::store::fixture::{Fixture, created};

    /// Such as the shell of a person.
    #[tokio::test]
    async fn what_goes_on_in_the_worktree_that_goes_is_named_in_the_log() {
        spawn_blocking(empty_with_and_without_a_process)
            .await
            .unwrap();
    }

    fn empty_with_and_without_a_process() {
        let Fixture { nook, project, .. } = &Fixture::new();
        let home = TempHome::new();
        let mut store = EventStore::open(nook, project).unwrap();
        let mut created = created("nook/1");
        created.worktree = home.path().join("worktree");
        fs::create_dir(&created.worktree).unwrap();
        let task = store.create_task(|_| created).unwrap();
        let teardown = Teardown {
            nook,
            supervisor: &Supervisor::new(),
            project,
            config: None,
            environment: Environment::default(),
            logs: nook.task_logs(project, task.id),
        };
        let log = || logged(|| teardown.empty(&store, &task)).1;
        let says = "these work in the worktree that goes";
        assert!(!log().contains(says));

        let mut cat = std::process::Command::new("cat");
        cat.current_dir(&task.worktree);
        cat.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut cat = crate::spawn::spawn_blocking(&mut cat).unwrap();
        // The system may not say where a process works that is just starting.
        let mut input = cat.stdin.take().unwrap();
        input.write_all(b"x\n").unwrap();
        let mut output = BufReader::new(cat.stdout.take().unwrap());
        output.read_line(&mut String::new()).unwrap();
        let named = log();
        let goes_on = cat.try_wait().unwrap().is_none();
        drop(input);
        cat.wait().unwrap();

        let ids = format!("ids=[{}]", cat.id());
        assert!(named.contains(says) && named.contains(&ids), "{named}");
        assert!(goes_on);
    }

    /// The names of the processes of the task are in the store.
    #[tokio::test]
    async fn the_temporary_files_stay_if_nobody_can_say_whether_the_task_left_a_process() {
        let remove_twice = || {
            let Fixture { nook, project, .. } = &Fixture::new();
            let mut store = EventStore::open(nook, project).unwrap();
            let task = store.create_task(|_| created("nook/1")).unwrap();
            let temporary = task_dir::create(nook, project, task.id).unwrap();
            let teardown = Teardown {
                nook,
                supervisor: &Supervisor::new(),
                project,
                config: None,
                environment: [("PATH", "/usr/bin:/bin")].into_iter().collect(),
                logs: nook.task_logs(project, task.id),
            };
            let rename = |from, to| {
                let sql = format!("ALTER TABLE {from} RENAME TO {to}");
                store.conn().execute_batch(&sql).unwrap();
            };

            rename("events", "gone");
            teardown.remove_rest(&store, &task);
            assert!(temporary.join(task_dir::MARK).exists());

            rename("gone", "events");
            teardown.remove_rest(&store, &task);
            assert!(!temporary.exists());
        };
        spawn_blocking(remove_twice).await.unwrap();
    }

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
