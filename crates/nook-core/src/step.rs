//! Running one step of a task: setup, the agent, or a check.
//!
//! A step is a process that leads its own process group in the worktree of the
//! task. However it ends, what is left of its group is stopped, so that nothing
//! it started can change the worktree during the next step.

use std::fs::File;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::environment::{CheckVariables, Environment, TaskVariables};
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId};
use crate::task_log::{self, Trimmer};
use crate::terminal::Host;
#[cfg(doc)]
use crate::terminal::TerminalError;

/// What every step of a task has in common.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Surroundings<'a> {
    pub(crate) task: &'a Task,
    pub(crate) project: &'a ProjectName,
    pub(crate) environment: &'a Environment,
    pub(crate) logs: &'a Path,
    /// What only a check gets.
    pub(crate) check: Option<CheckVariables<'a>>,
}

/// A command that is ready to run as a step, with what limits its logs.
#[derive(Debug)]
pub(crate) struct StepCommand {
    command: Command,
    trimmer: Trimmer,
}

/// What the terminal of an interactive step calls itself. The clients show its
/// screen with `vt100`, which understands what a program prints for an xterm,
/// whatever terminal they run in.
const TERM: &str = "xterm-256color";

/// A command that is ready to run as a step on a terminal.
#[derive(Debug)]
pub(crate) struct TerminalCommand<'a> {
    command: Command,
    trimmer: Trimmer,
    /// Where the output of the terminal goes.
    log: File,
    logs: &'a Path,
}

impl<'a> Surroundings<'a> {
    /// Lets `command` run in the worktree with the environment of the task and
    /// write to the log files of `step`.
    pub(crate) fn apply(&self, mut command: Command, step: &str) -> Result<StepCommand, Error> {
        let trimmer = task_log::redirect(&mut command, self.logs, step)?;
        self.set_up(&mut command);
        Ok(StepCommand { command, trimmer })
    }

    /// Like [`Surroundings::apply`], for a step that runs on a terminal. All of its
    /// output goes to the log file for the standard output, because a terminal
    /// does not tell the two apart.
    pub(crate) fn apply_on_terminal(
        &self,
        mut command: Command,
        step: &str,
    ) -> Result<TerminalCommand<'a>, Error> {
        let ([log, _], trimmer) = task_log::create(self.logs, step)?;
        self.set_up(&mut command);
        command.env("TERM", TERM);
        Ok(TerminalCommand {
            command,
            trimmer,
            log,
            logs: self.logs,
        })
    }

    fn set_up(&self, command: &mut Command) {
        command.current_dir(&self.task.worktree);
        self.environment.apply(
            command,
            &TaskVariables {
                id: self.task.id,
                worktree: &self.task.worktree,
                project: self.project,
                branch: &self.task.branch,
                check: self.check,
            },
        );
    }
}

/// Why a step is over.
#[derive(Debug)]
pub(crate) enum End {
    Exited(ExitStatus),
    /// `cancel` completed first.
    Interrupted,
    /// The user finished the session first. Only a step on a terminal can end so.
    Finished,
    /// The timeout passed first.
    TimedOut,
}

/// A step that is over.
#[derive(Debug)]
pub(crate) struct Ended {
    /// The error is that of waiting for the process or of recording its session.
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

/// Runs `command` for the task `id` on a terminal, which the clients of `host` see
/// and type on, until it exits, nothing came from it or from a client for
/// `timeout`, a client finishes the session, or `cancel` completes.
///
/// # Errors
///
/// Returns the errors of [`Supervisor::spawn_on_terminal_for_task`], and
/// [`TerminalError::RecordSession`] if the recording cannot be started. A later failure to
/// record is in [`Ended::end`].
pub(crate) async fn run_on_terminal(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    command: TerminalCommand<'_>,
    host: &mut Host,
    timeout: Duration,
    cancel: impl Future<Output = ()>,
) -> Result<Ended, Error> {
    let TerminalCommand {
        command,
        trimmer,
        log,
        logs,
    } = command;
    let started = Instant::now();
    let finished = host.finished();
    let prepared = host.prepare(logs, log)?;
    let (spawned, pty) = supervisor
        .spawn_on_terminal_for_task(store, id, command, prepared.size)
        .await?;
    let mut screen = prepared.run(pty);
    let pgid = spawned.pgid;
    tracing::info!(task = %id, pgid, "started a step on a terminal");
    let end = tokio::select! {
        biased;
        exit = spawned.wait() => exit.map(End::Exited),
        () = cancel => Ok(End::Interrupted),
        () = finished => Ok(End::Finished),
        idle = screen.until_idle(timeout) => idle.map(|()| End::TimedOut),
    };
    let duration = started.elapsed();
    let daemon_stopping = supervisor.is_stopping();
    let stopped = tokio::select! {
        stopped = supervisor.stop(pgid) => stopped,
        // The step cannot finish its exit while nobody reads its output.
        never = screen.forever() => match never {},
    };
    let recorded = screen.finish();
    trimmer.finish().await;
    Ok(Ended {
        end: end.and_then(|end| recorded.map(|()| end)),
        duration,
        daemon_stopping,
        stopped,
    })
}
