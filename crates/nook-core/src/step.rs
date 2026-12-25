//! Running one step of a task: setup, the agent, or a check.
//!
//! A step is a process that leads its own process group in the worktree of the
//! task. However it ends, what is left of its group is stopped, so that nothing
//! it started can change the worktree during the next step.

use std::convert::Infallible;
use std::fs::File;
use std::future::pending;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use pty_process::Pts;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::account::InUse;
use crate::environment::{CheckVariables, Environment, TaskVariables};
use crate::event::{ProcessGroupStarted, ProcessesLeft};
use crate::project::ProjectName;
use crate::recovery::boot_id;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId};
use crate::task_log::{self, Trimmer};
use crate::terminal::{Host, Screen};

/// What every step of a task has in common.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Surroundings<'a> {
    pub(crate) task: &'a Task,
    pub(crate) project: &'a ProjectName,
    pub(crate) environment: &'a Environment,
    pub(crate) logs: &'a Path,
    /// What only a check gets.
    pub(crate) check: Option<CheckVariables<'a>>,
    /// Whether `task` only stands for a [trial](crate::trial), which has no ID.
    pub(crate) is_trial: bool,
}

/// A command that is ready to run as a step, with what limits its logs.
pub(crate) struct StepCommand<'h> {
    /// The step within its run, which its log files are named after.
    step: String,
    command: Command,
    /// `None` without log files.
    trimmer: Option<Trimmer>,
    /// Only a step on a terminal has them.
    terminal: Option<(Pts, Screen<'h>)>,
    /// Whether it is the agent, which may not decide about tasks.
    pub(crate) is_agent: bool,
    /// The account of the agent, which nobody can remove until the step is over.
    pub(crate) account: Option<InUse>,
    /// The process group of the same task that goes on beside it, if there is one.
    pub(crate) beside: Option<u32>,
    /// Gets the ID of the process group once it is recorded, for whoever lets other processes join
    /// it. Dropped without one if the step does not start.
    pub(crate) started: Option<oneshot::Sender<u32>>,
}

impl StepCommand<'static> {
    /// `command` as `step`, which has no log files. The caller says where it prints to.
    pub(crate) fn without_logs(step: &str, command: Command) -> Self {
        Self {
            step: step.to_owned(),
            command,
            trimmer: None,
            terminal: None,
            is_agent: false,
            beside: None,
            started: None,
            account: None,
        }
    }
}

/// What the terminal of an interactive step calls itself. The clients show its
/// screen with `vt100`, which understands what a program prints for an xterm,
/// whatever terminal they run in.
pub(crate) const TERM: &str = "xterm-256color";

impl Surroundings<'_> {
    /// Lets `command` run in the worktree with the environment of the task and
    /// write to the log files of `step`.
    ///
    /// With a `host`, it runs on a terminal, which the clients of the host see and
    /// type on, and gets the `TERM` of that terminal. All of its output then goes to
    /// the log file for the standard output, because a terminal does not tell the two
    /// apart.
    pub(crate) fn apply<'h>(
        &self,
        command: Command,
        step: &str,
        host: Option<&'h mut Host>,
    ) -> Result<StepCommand<'h>, Error> {
        self.apply_to(task_log::create(self.logs, step)?, command, step, host)
    }

    /// Like [`apply`](Self::apply) without a host, but the log files keep what an earlier
    /// command of the same `step` wrote, and `line` comes after it.
    pub(crate) fn apply_after(
        &self,
        line: &str,
        command: Command,
        step: &str,
    ) -> Result<StepCommand<'static>, Error> {
        self.apply_to(task_log::go_on(self.logs, step, line)?, command, step, None)
    }

    fn apply_to<'h>(
        &self,
        ([stdout, stderr], trimmer): ([File; 2], Trimmer),
        mut command: Command,
        step: &str,
        host: Option<&'h mut Host>,
    ) -> Result<StepCommand<'h>, Error> {
        command.current_dir(&self.task.worktree);
        self.environment.apply(
            &mut command,
            &TaskVariables {
                id: (!self.is_trial).then_some(self.task.id),
                worktree: &self.task.worktree,
                project: self.project,
                branch: &self.task.branch,
                check: self.check,
            },
        );
        let terminal = if let Some(host) = host {
            // After the environment, which clears what the command had. A `TERM` in it
            // is about another terminal.
            command.env("TERM", TERM);
            Some(host.open(self.logs, stdout)?)
        } else {
            command.stdout(stdout).stderr(stderr);
            None
        };
        Ok(StepCommand {
            step: step.to_owned(),
            command,
            trimmer: Some(trimmer),
            terminal,
            is_agent: false,
            account: None,
            beside: None,
            started: None,
        })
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

/// Runs `command` for the task `id` until it exits, `timeout` passes, or `cancel`
/// completes. A step on a terminal has until nothing came from it or from a client
/// for `timeout`, and is over as well when a client finishes the session.
///
/// Its process group is recorded, so that the next daemon can stop it after a
/// crash. If the group cannot be recorded, it is stopped again.
///
/// What still runs although the group was stopped is recorded too, and goes on.
///
/// # Errors
///
/// Fails if the boot ID cannot be read, and as [`Supervisor::spawn`] and
/// [`EventStore::record_process_group`] do. A failure to record the session is in
/// [`Ended::end`].
pub(crate) async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    command: StepCommand<'_>,
    timeout: Duration,
    cancel: impl Future<Output = ()>,
) -> Result<Ended, Error> {
    let StepCommand {
        step,
        command,
        trimmer,
        terminal,
        is_agent,
        account: _in_use,
        beside,
        started: tell,
    } = command;
    let (terminal, mut screen) = terminal.unzip();
    // Read before the process starts, so that a failure leaves no process.
    let boot_id =
        boot_id().map_err(|source| Error::failed("could not read the boot ID", source))?;
    // Taken before the process starts, because recording its group takes time
    // in which the step already runs.
    let started = Instant::now();
    let mut spawned = if is_agent {
        supervisor.spawn_agent(command, terminal)
    } else {
        supervisor.spawn(command, terminal)
    }?;
    let (pgid, trace) = (spawned.pgid, spawned.trace.take());
    let group = ProcessGroupStarted {
        pgid,
        boot_id,
        beside,
    };
    if let Err(error) = store.record_process_group(id, group) {
        // Nobody reads the output, so the process could not finish its exit.
        drop(screen);
        if let Err(error) = supervisor.stop(pgid).await {
            tracing::error!(%error, "could not stop a process group that was not recorded");
        }
        return Err(error);
    }
    tracing::info!(task = %id, pgid, "started a step");
    if let Some(tell) = tell {
        // The step goes on if nobody wants to know it anymore.
        let _ = tell.send(pgid);
    }
    let end = tokio::select! {
        // A step that has exited is judged by its exit code, even if the
        // timeout or a cancel request arrives at the same moment.
        biased;
        exit = spawned.wait() => exit.map(End::Exited),
        () = cancel => Ok(End::Interrupted),
        end = until_over(screen.as_mut(), timeout) => end,
    };
    let duration = started.elapsed();
    let daemon_stopping = supervisor.is_stopping();
    let stopped = tokio::select! {
        stopped = supervisor.stop(pgid) => stopped,
        // The step cannot finish its exit while nobody reads its output.
        never = keep_reading(screen.as_mut()) => match never {},
    };
    // What it runs beside is stopped at the same time, and usually ends the task at once. The next
    // daemon looks only for the processes of a task that has not ended.
    if beside.is_some() {
        supervisor.left_to_shutdown(pgid).await;
    }
    let recorded = screen.map_or(Ok(()), Screen::finish);
    if let Some(trimmer) = trimmer {
        trimmer.finish().await;
    }
    // A shutdown takes over the group, which can then still have processes.
    if stopped.is_ok()
        && !supervisor.is_stopping()
        && let Some(trace) = trace
        && let Some(processes) = trace.left().await
    {
        tracing::info!(task = %id, step, ?processes, "a step left processes");
        // Not worth an end of the task.
        if let Err(error) = store.record_processes_left(id, ProcessesLeft { step, processes }) {
            tracing::error!(%error, "could not record the processes that a step left");
        }
    }
    Ok(Ended {
        end: end.and_then(|end| recorded.map(|()| end)),
        duration,
        daemon_stopping,
        stopped,
    })
}

/// Waits until a step that has not exited has to end.
async fn until_over(screen: Option<&mut Screen<'_>>, timeout: Duration) -> Result<End, Error> {
    if let Some(screen) = screen {
        return screen.until_over(timeout).await;
    }
    sleep(timeout).await;
    Ok(End::TimedOut)
}

/// Passes on what a terminal shows while its step is being stopped.
async fn keep_reading(screen: Option<&mut Screen<'_>>) -> Infallible {
    match screen {
        Some(screen) => screen.forever().await,
        None => pending().await,
    }
}
