//! Running the checks of a task and deciding whether it passed.
//!
//! The checks run one after another in the task's worktree, in the order of
//! `nook.toml`, each as the leader of its own process group. All of them run
//! even if one fails. Only their exit codes and timeouts decide the verdict,
//! never what the agent said.
//!
//! However a check ends, its whole process group is stopped before the next
//! one starts, so that a process it left behind cannot affect another check.
//! Before each check, the worktree must still hold the commit to verify. An
//! earlier check may have changed it, and the result would then belong to
//! something that no commit has.
//!
//! Each result is recorded with what it ran against: the commit, the commit
//! that the configuration was read from, and the hash of the environment.

use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;

use tokio::process::Command;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::config;
use crate::daemon::Supervisor;
use crate::environment::{Environment, TaskVariables};
use crate::error::{describe, describe_exit};
use crate::event::{CheckOutcome, CheckResult, RefChange, StateChanged};
use crate::prepared;
use crate::project::ProjectName;
use crate::refs;
use crate::store::EventStore;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
use crate::task_log::{self, Trimmer};
use crate::transition::Trigger;

/// One run of the checks of a task.
#[derive(Debug, Clone, Copy)]
pub struct CheckRun<'a> {
    /// The task, which must be Verifying.
    pub task: &'a Task,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The checks to run, in order. Never empty.
    pub checks: &'a [config::Check],
    /// The commit to verify, which the worktree has checked out.
    pub commit: &'a str,
    /// The commit that the configuration was read from.
    pub base_commit: &'a str,
    /// Git in the worktree, opened before the agent started.
    pub git: &'a Arc<TaskGit>,
    /// The configuration that the worktree was prepared with.
    pub prepared: &'a config::Worktree,
    /// The environment of the project, with its `[env]` applied.
    pub environment: &'a Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
}

/// Runs every check of a Verifying task and returns the task, which is then
/// Passed, Failed, or Error.
///
/// Each command runs with `/bin/sh -c` in the worktree, with its standard input
/// closed. A check passes if it exits with code 0. It fails if it exits in any
/// other way or runs longer than its timeout. The task is Passed if every check
/// passed, and Failed otherwise.
///
/// The output of the first check goes to `check-1.stdout` and `check-1.stderr`
/// in the log directory, that of the second to `check-2.stdout` and
/// `check-2.stderr`, and so on. The files are numbered because the name of a
/// check can hold characters that a file name cannot. The recorded results of
/// the task are in the same order.
///
/// The task moves to Error, and the remaining checks do not run, if the worktree
/// does not match the commit when a check is about to start, a log of the check
/// cannot be opened, the check cannot be started, its process group cannot
/// be stopped, its result cannot be recorded, or the supervisor shuts down or
/// `cancel` completes while it runs.
///
/// The checks run code that the agent wrote, so `changed_refs` is awaited after
/// the last one, and the refs it returns move the task to Error.
///
/// # Errors
///
/// Returns the error of `changed_refs` and those of [`EventStore::change_state`], among them
/// [`Error::TaskStateMismatch`] if the task is not Verifying. A failure of a
/// check is not an error here: the returned task tells it.
pub async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: CheckRun<'_>,
    changed_refs: impl Future<Output = Result<Vec<RefChange>, Error>>,
    cancel: impl Future<Output = ()>,
) -> Result<Task, Error> {
    let id = run.task.id;
    let (trigger, reason) = verdict(supervisor, store, &run, pin!(cancel)).await;
    tracing::info!(task = %id, %trigger, reason, "the checks ended");
    let change = StateChanged::new(TaskState::Verifying, trigger, reason)?;
    if matches!(trigger, Trigger::ChecksPassed | Trigger::CheckFailed) {
        let task = refs::record(store, run.task.clone(), changed_refs.await?)?;
        if task.state != TaskState::Verifying {
            return Ok(task);
        }
        store.change_state(id, change)
    } else {
        let task = store.change_state(id, change)?;
        refs::record(store, task, changed_refs.await?)
    }
}

/// Runs the checks and returns what they decide and why.
async fn verdict(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &CheckRun<'_>,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> (Trigger, String) {
    let mut failures = Vec::new();
    for (number, check) in (1..).zip(run.checks) {
        match run_one(supervisor, store, run, number, check, cancel.as_mut()).await {
            Ok(None) => {}
            Ok(Some(failure)) => failures.push(format!("{:?} {failure}", check.name)),
            Err(error @ Error::Interrupted { .. }) => {
                return (Trigger::Interrupted, describe(&error));
            }
            Err(error) => {
                return (
                    Trigger::CheckNotStarted,
                    format!(
                        "could not run the check {:?}: {}",
                        check.name,
                        describe(&error)
                    ),
                );
            }
        }
    }
    if failures.is_empty() {
        (Trigger::ChecksPassed, "every check passed".to_owned())
    } else {
        (
            Trigger::CheckFailed,
            format!("checks failed: {}", failures.join(", ")),
        )
    }
}

/// Runs `check`, the `number`th from 1, to its end, stops what is left of its
/// process group, and records the result. Returns how the check failed, or
/// `None` if it passed.
async fn run_one(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &CheckRun<'_>,
    number: usize,
    check: &config::Check,
    cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Option<String>, Error> {
    let (git, commit) = (run.git.clone(), run.commit.to_owned());
    let prepared: Vec<PathBuf> = prepared::paths(run.prepared).collect();
    spawn_blocking(move || git.ensure_matches(&commit, &prepared))
        .await
        .expect("comparing the worktree does not panic")?;
    // Taken before the process starts, because recording its group takes time
    // in which the check already runs.
    let started = Instant::now();
    let (command, trimmer) = command(run, number, check)?;
    let spawned = supervisor
        .spawn_for_task(store, run.task.id, command)
        .await?;
    let pgid = spawned.pgid;
    let mut interrupted = false;
    let exit = tokio::select! {
        // A check that has exited is judged by its exit code, even if the
        // timeout or a cancel request arrives at the same moment.
        biased;
        exit = spawned.wait() => Some(exit),
        () = cancel => {
            interrupted = true;
            None
        }
        () = sleep(check.timeout) => None,
    };
    let duration = started.elapsed();
    // The shutdown signals the check, so how it ended says nothing about the
    // commit.
    let stopping = supervisor.is_stopping();
    let stopped = supervisor.stop(pgid).await;
    trimmer.finish().await;
    if stopping {
        return Err(Error::DaemonStopping);
    }
    stopped?;
    if interrupted {
        return Err(Error::Interrupted {
            step: format!("the check {:?}", check.name),
        });
    }

    let (outcome, exit_code, failure) = match exit.transpose()? {
        Some(status) if status.success() => (CheckOutcome::Passed, status.code(), None),
        Some(status) => (
            CheckOutcome::Failed,
            status.code(),
            Some(describe_exit(status)),
        ),
        None => (
            CheckOutcome::TimedOut,
            None,
            Some(format!("timed out after {:?}", check.timeout)),
        ),
    };
    tracing::info!(task = %run.task.id, check = check.name, ?outcome, ?duration, "a check ended");
    store.record_check(
        run.task.id,
        CheckResult {
            name: check.name.clone(),
            outcome,
            exit_code,
            duration,
            commit: run.commit.to_owned(),
            base_commit: run.base_commit.to_owned(),
            env_hash: run.environment.hash().to_string(),
        },
    )?;
    Ok(failure)
}

fn command(
    run: &CheckRun<'_>,
    number: usize,
    check: &config::Check,
) -> Result<(Command, Trimmer), Error> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", &check.command])
        .current_dir(&run.task.worktree);
    let trimmer = task_log::redirect(&mut command, run.logs, &task_log::check_step(number))?;
    run.environment.apply(
        &mut command,
        &TaskVariables {
            id: run.task.id,
            worktree: &run.task.worktree,
            project: run.project,
            branch: &run.task.branch,
        },
    );
    Ok((command, trimmer))
}
