//! Running `worktree.teardown` in a worktree, and then removing it.

use std::fs;
use std::future::pending;
use std::path::{Path, PathBuf};

use tokio::process::Command;
use tokio::runtime::Handle;

use super::away;
use super::clean::{check_no_changes, not_removed, remove_worktree};
use super::protocol::Problems;
use super::rest::Keeper;
use super::submodules;
use crate::Error;
use crate::config;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::WorktreePrepared;
use crate::left;
use crate::limit;
use crate::paths::NookDir;
use crate::prepared;
use crate::private;
use crate::project::ProjectName;
use crate::step::{self, End, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::Task;
use crate::task_dir;
use crate::task_git::TaskGit;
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
/// [`ProjectLock`](crate::lock::ProjectLock).
///
/// # Errors
///
/// Fails if the worktree cannot be removed, as when something other than the paths
/// `untracked_prepared` is not committed. Also fails if the daemon stops meanwhile, or if somebody
/// makes a commit in a submodule that is nowhere else. The worktree then stays, so the teardown
/// runs again the next time. After such a commit, the worktree [gets its files
/// back](Teardown::put_back).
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
    let made_at = history.made_at.as_deref();
    let remove = || remove_worktree(repo, worktree, git, untracked_prepared, made_at, keeper);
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
    let submodules = check_removable(git, untracked_prepared, made_at, keeper)?;
    let teardown_failure = match &teardown.config {
        Some(config) => teardown.run(config, store, task)?,
        None => None,
    };
    teardown.empty(store, task);
    // Somebody can have worked in it meanwhile.
    if teardown.config.is_none() {
        check_removable(git, untracked_prepared, made_at, keeper)?;
    } else {
        // Everything of the task is committed, so only files that the teardown left are lost. But
        // a commit in a submodule is on no branch of the repository.
        submodules::check(git, &submodules, made_at, keeper).map_err(|error| {
            let placed = history.placed.as_ref();
            let done = teardown.put_back(task, git, &submodules, placed);
            Error::other(format!("{}; {done}", describe(&error)))
        })?;
    }
    let left = away::remove(repo, worktree, git.git_dir(), teardown.keeper(task))?;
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
/// says what `made_at` and `keeper` are for.
pub(super) fn check_removable(
    git: &TaskGit,
    untracked_prepared: &[PathBuf],
    made_at: Option<&str>,
    keeper: Option<Keeper<'_>>,
) -> Result<Vec<PathBuf>, Error> {
    let prepared = untracked_prepared.iter().cloned().collect();
    check_no_changes(git, &prepared)?;
    if git.git_dir().join("locked").exists() {
        let why = "it is locked; unlock it with git worktree unlock";
        return Err(not_removed(git.worktree(), why));
    }
    let submodules = git.submodules()?;
    submodules::check(git, &submodules, made_at, keeper)?;
    Ok(submodules)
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

    /// Gives the worktree of `task`, which stays although the teardown has run, the
    /// [files back](TaskGit::put_back) that it had before. Or else a later drop would commit what
    /// the teardown did as work of the task. What Nook and the setup `placed` stays, as far as it
    /// is as it was, and the setup runs again before a recheck, because the teardown can have
    /// deleted what Git ignores. Returns what a person has to know of it.
    fn put_back(
        &self,
        task: &Task,
        git: &TaskGit,
        submodules: &[PathBuf],
        placed: Option<&WorktreePrepared>,
    ) -> String {
        let aside = (1..).map(|number| {
            let mut path = task.worktree.as_os_str().to_owned();
            // A branch name cannot contain `~`, so no worktree has this path.
            path.push(format!("~teardown-{number}"));
            PathBuf::from(path)
        });
        // An earlier one can have files of a person.
        let aside = { aside }.find(|path| fs::symlink_metadata(path).is_err());
        let aside = aside.expect("there is always another number");
        let kept = placed.map_or_default(|placed| prepared::unchanged(placed, &task.worktree));
        let done = git.put_back(submodules, &kept, &aside);
        let note = self.nook.setup_again(self.project, task.id);
        let noted = private::replace(&note, b"the teardown has run\n").map_err(|error| {
            let what = format!("could not write {}", note.display());
            Error::failed(what, error)
        });

        let mut says = "the teardown has run already, and runs again the next time".to_owned();
        if aside.exists() {
            says += "; what was written in the worktree meanwhile is in ";
            says += &aside.to_string_lossy();
        }
        if let Err(error) = done.and(noted) {
            says += "; not everything in the worktree is as it was before: ";
            says += &describe(&error);
        }
        says
    }

    /// What takes the files of the worktree of `task` that cannot be deleted.
    fn keeper(&self, task: &Task) -> Keeper<'_> {
        Keeper {
            nook: self.nook,
            project: self.project,
            whose: task.id.into(),
        }
    }

    /// Makes sure that nothing of `task` runs in its worktree, which goes now, also if something
    /// could not be stopped, because the user is done with the task.
    fn empty(&self, store: &EventStore, task: &Task) {
        left::remove::stop_left(self.nook, self.project, store, task);
        Handle::current().block_on(left::stop::log_who_works_in(task));
    }

    /// Removes what is left of `task`, whose worktree is gone: its processes, its temporary
    /// files, unless something [can still need them](left::remove::NeededBy), and the note that its setup has to run again. Does nothing if it is gone too.
    pub(super) fn remove_rest(&self, store: &EventStore, task: &Task) {
        // Usually there is none.
        let _ = fs::remove_file(self.nook.setup_again(self.project, task.id));
        let needed_by = left::remove::stop_left(self.nook, self.project, store, task);
        left::remove::remove_temporary(self.nook, self.project, task.id.into(), needed_by);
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
        let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
        let check = || check_removable(&git, &[PathBuf::from(".env")], None, None);
        repo.write(".env", "TOKEN=1\n");
        check().unwrap();

        repo.write("new", "x\n");
        let error = check().unwrap_err().to_string();
        assert!(error.contains("uncommitted changes"), "{error}");
        assert!(error.contains("?? new"), "{error}");
        assert!(!error.contains(".env"), "{error}");
    }
}
