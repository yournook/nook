//! Running one step of a task: setup, the agent, or a check.
//!
//! A step is a process that leads its own process group in the worktree of the
//! task. However it ends, what is left of its group is stopped, so that nothing
//! it started can change the worktree during the next step.

use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::environment::{Environment, TaskVariables};
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId};
use crate::task_log::{self, Trimmer};

/// What every step of a task has in common.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Surroundings<'a> {
    pub(crate) task: &'a Task,
    pub(crate) project: &'a ProjectName,
    pub(crate) environment: &'a Environment,
    pub(crate) logs: &'a Path,
    /// The file with the diff of the task, once there is one.
    pub(crate) diff: Option<&'a Path>,
}

/// A command that is ready to run as a step, with what limits its logs.
#[derive(Debug)]
pub(crate) struct StepCommand {
    command: Command,
    trimmer: Trimmer,
}

impl Surroundings<'_> {
    /// Lets `command` run in the worktree with the environment of the task and
    /// write to the log files of `step`.
    pub(crate) fn apply(&self, mut command: Command, step: &str) -> Result<StepCommand, Error> {
        command.current_dir(&self.task.worktree);
        let trimmer = task_log::redirect(&mut command, self.logs, step)?;
        self.environment.apply(
            &mut command,
            &TaskVariables {
                id: self.task.id,
                worktree: &self.task.worktree,
                project: self.project,
                branch: &self.task.branch,
                diff: self.diff,
            },
        );
        Ok(StepCommand { command, trimmer })
    }
}

/// Why a step is over.
#[derive(Debug)]
pub(crate) enum End {
    Exited(ExitStatus),
    /// `cancel` completed first.
    Interrupted,
    /// The timeout passed first.
    TimedOut,
}

/// A step that is over.
#[derive(Debug)]
pub(crate) struct Ended {
    /// The error is that of waiting for the process.
    pub(crate) end: Result<End, Error>,
    pub(crate) duration: Duration,
    /// Whether the daemon was shutting down by then. The shutdown signals the
    /// step, so `end` may say nothing about the step itself.
    pub(crate) daemon_stopping: bool,
    /// Whether the rest of the process group could be stopped.
    pub(crate) stopped: Result<(), Error>,
}

/// Runs `command` for the task `id` until it exits, `timeout` passes, or
/// `cancel` completes.
///
/// # Errors
///
/// Returns the errors of [`Supervisor::spawn_for_task`].
pub(crate) async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    StepCommand { command, trimmer }: StepCommand,
    timeout: Duration,
    cancel: impl Future<Output = ()>,
) -> Result<Ended, Error> {
    // Taken before the process starts, because recording its group takes time
    // in which the step already runs.
    let started = Instant::now();
    let spawned = supervisor.spawn_for_task(store, id, command).await?;
    let pgid = spawned.pgid;
    tracing::info!(task = %id, pgid, "started a step");
    let end = tokio::select! {
        // A step that has exited is judged by its exit code, even if the
        // timeout or a cancel request arrives at the same moment.
        biased;
        exit = spawned.wait() => exit.map(End::Exited),
        () = cancel => Ok(End::Interrupted),
        () = sleep(timeout) => Ok(End::TimedOut),
    };
    let duration = started.elapsed();
    let daemon_stopping = supervisor.is_stopping();
    let stopped = supervisor.stop(pgid).await;
    trimmer.finish().await;
    Ok(Ended {
        end,
        duration,
        daemon_stopping,
        stopped,
    })
}
