//! Running one step of a task: setup, the agent, or a check.
//!
//! A step is a process that leads its own process group in the worktree of the
//! task. However it ends, what is left of its group is stopped, so that nothing
//! it started can change the worktree during the next step.

#[cfg(test)]
mod tests;

use std::convert::Infallible;
use std::fs::File;
use std::future::{pending, ready};
use std::path::Path;
use std::pin::{Pin, pin};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::account::InUse;
use crate::environment::{CheckVariables, Environment, TaskVariables};
use crate::event::{AgentStarted, ProcessGroupStarted, ProcessesLeft};
use crate::launch::{Launch, Launched, Output, never_ran};
use crate::left::{Trace, group};
use crate::project::ProjectName;
use crate::recovery::boot_id;
use crate::recovery::event::Leader;
use crate::retry_stop::with_daemon::stopped_too;
use crate::store::EventStore;
use crate::supervisor::{Spawned, Supervisor};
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
    /// It gets only the environment that is set here, and prints to `output`.
    command: Command,
    output: Output,
    /// `None` without log files.
    trimmer: Option<Trimmer>,
    /// Only a step on a terminal has one.
    screen: Option<Screen<'h>>,
    /// Whether it is the agent, which may not decide about tasks.
    pub(crate) is_agent: bool,
    /// The account of the agent, which nobody can remove until the step is over.
    pub(crate) account: Option<InUse>,
    /// The leader of the process group of the same task that goes on beside it, if there is one.
    pub(crate) beside: Option<Leader>,
    /// Gets the ID of the process group once it is recorded, for whoever lets other processes join
    /// it. Dropped without one if the step does not start.
    pub(crate) started: Option<oneshot::Sender<u32>>,
}

impl StepCommand<'static> {
    /// `command` as `step`, which has no log files and prints to `output`.
    pub(crate) fn without_logs(step: &str, command: Command, output: [Stdio; 2]) -> Self {
        Self {
            step: step.to_owned(),
            command,
            output: Output::To(output),
            trimmer: None,
            screen: None,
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
        let (output, screen) = if let Some(host) = host {
            // After the environment, which clears what the command had. A `TERM` in it
            // is about another terminal.
            command.env("TERM", TERM);
            let (terminal, screen) = host.open(self.logs, stdout)?;
            (Output::Terminal(terminal), Some(screen))
        } else {
            (Output::To([stdout.into(), stderr.into()]), None)
        };
        Ok(StepCommand {
            step: step.to_owned(),
            command,
            output,
            trimmer: Some(trimmer),
            screen,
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
    /// Whether the daemon was shutting down by then, or right after the same
    /// [signal](crate::retry_stop::with_daemon). The shutdown signals the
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
/// crash. The command runs only after that, see [`launch`](crate::launch). It never runs if the
/// group cannot be recorded, or if `cancel` has completed by then. That an agent runs is recorded too.
///
/// What still runs although the group was stopped is recorded too, and goes on.
///
/// # Errors
///
/// Fails if the boot ID cannot be read, and as [`Supervisor::launch`],
/// [`EventStore::record_process_group`], and [`Launch::let_go`](crate::launch::Launch::let_go) do.
/// The command has not run then. A failure to record the session is in [`Ended::end`].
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
        output,
        trimmer,
        mut screen,
        is_agent,
        account: _in_use,
        beside,
        started: tell,
    } = command;
    // Read before the process starts, so that a failure leaves no process.
    let boot_id =
        boot_id().map_err(|source| Error::failed("could not read the boot ID", source))?;
    let (mut spawned, launch) = supervisor.launch(&command, output, is_agent)?;
    let (pgid, trace) = (spawned.pgid, spawned.trace.take());
    let leader = Leader {
        pgid,
        // It still waits, so it is there to be asked about.
        started: group::started(pgid).await,
        mark: trace.as_ref().and_then(Trace::mark),
    };
    let is_beside = beside.is_some();
    let group = ProcessGroupStarted::new(leader, boot_id, beside);
    let recorded = store.record_process_group(id, group);
    // The command does not run while its group is being recorded, so that is not its time.
    let started = Instant::now();
    let end = match recorded {
        Ok(()) => {
            let begins = || {
                tracing::info!(task = %id, pgid, "started a step");
                // Without the event, the agent counts as one that never got its text, and the next
                // one is told it once more. That is no reason to stop this one.
                if is_agent
                    && let Err(error) = store.record_agent_started(id, AgentStarted { pgid })
                {
                    tracing::error!(task = %id, %error, "could not record that the agent runs");
                }
                // The step goes on if nobody wants to know it anymore.
                let _ = tell.map(|tell| tell.send(pgid));
            };
            let over = pin!(async {
                tokio::select! {
                    biased;
                    () = cancel => Ok(End::Interrupted),
                    end = until_over(screen.as_mut(), timeout) => end,
                }
            });
            until_end(supervisor, launch, spawned, begins, over).await
        }
        Err(error) => {
            // The process ends without having run the command.
            drop(launch);
            Err(error)
        }
    };
    let end = match end {
        Ok(end) => end,
        Err(error) => {
            // Nobody reads the output, so the process could not finish its exit.
            drop(screen);
            if let Err(error) = supervisor.stop(pgid).await {
                tracing::error!(%error, "could not stop a process whose command did not run");
            }
            return Err(error);
        }
    };
    let duration = started.elapsed();
    let daemon_stopping = supervisor.is_stopping();
    let stopped = tokio::select! {
        stopped = supervisor.stop(pgid) => stopped,
        // The step cannot finish its exit while nobody reads its output.
        never = keep_reading(screen.as_mut()) => match never {},
    };
    let daemon_stopping = stopped_too(supervisor, store, id, &end, daemon_stopping).await;
    // What it runs beside is stopped at the same time, and usually ends the task at once. The next
    // daemon looks only for the processes of a task that has not ended.
    if is_beside {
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

/// Lets the command of a waiting process run until it exits or `over` completes. Calls `begins` once
/// it runs. It never does if `over` completes at once. If `over` completes just when the command starts,
/// the command can run for a moment without that call, until the caller stops it. An agent then counts as
/// one that did not get its text, so the next one is told it once more.
///
/// Fails if the command cannot run, also if the process was killed before that, so that this does not
/// pass for a result of the command. The error in the result is that of what came after that.
async fn until_end(
    supervisor: &Supervisor,
    launch: Launch,
    process: Spawned,
    begins: impl FnOnce(),
    mut over: Pin<&mut impl Future<Output = Result<End, Error>>>,
) -> Result<Result<End, Error>, Error> {
    tokio::select! {
        biased;
        end = over.as_mut() => return Ok(end),
        () = ready(()) => {}
    }
    tokio::select! {
        // A step that has exited is judged by its exit code, even if the
        // timeout or a cancel request arrives at the same moment.
        biased;
        exit = async {
            match launch.let_go().await? {
                Launched::Runs => {
                    begins();
                    Ok(process.wait().await.map(End::Exited))
                }
                Launched::Ended { program } => {
                    let status = process.wait().await?;
                    // The shutdown signals what waits too.
                    Err(if supervisor.is_stopping() {
                        Error::daemon_stopping()
                    } else {
                        never_ran(&program, status)
                    })
                }
            }
        } => exit,
        end = over => Ok(end),
    }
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
