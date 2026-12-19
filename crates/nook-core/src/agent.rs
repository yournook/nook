//! Running the coding agent of a task.
//!
//! The agent runs as the leader of its own process group in the task's worktree:
//! with [`run`] without any input, and with [`converse`] on a terminal where
//! clients type ([`crate::terminal`]). Its exit code decides only whether the task
//! goes on to Verifying. Whether the work is good is for the checks to say.
//!
//! However the agent ends, its whole process group is stopped before the task
//! leaves Running. A process that the agent left in the background could
//! otherwise change the worktree while it is committed and checked.

use std::path::Path;

use tokio::process::Command;

use crate::Error;
use crate::config::{self, PROMPT};
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::{AgentPrompted, StateChanged};
use crate::project::ProjectName;
use crate::step::{self, End, Ended, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId, TaskState};
use crate::terminal::Host;
use crate::transition::Trigger;

/// One run of an agent.
#[derive(Debug, Clone, Copy)]
pub struct AgentRun<'a> {
    /// The task, which must be Preparing and have a prepared worktree.
    pub task: &'a Task,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The agent to run.
    pub agent: &'a config::Agent,
    /// What the user wrote. The agent gets it inside its own
    /// [`prompt`](config::Agent::prompt). Without it, the arguments that contain
    /// `{prompt}` are left out.
    pub prompt: Option<&'a str>,
    /// The environment of the project, with its `[env]` applied.
    pub environment: &'a Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
}

impl<'a> AgentRun<'a> {
    fn surroundings(&self) -> Surroundings<'a> {
        Surroundings {
            task: self.task,
            project: self.project,
            environment: self.environment,
            logs: self.logs,
            check: None,
        }
    }
}

/// Runs the agent of a prepared task to its end and returns the task, which is
/// then Verifying or Error.
///
/// The task moves to Running, and then to Verifying if the agent exits with
/// code 0. It moves to Error, with the reason, if a log cannot be opened, the
/// agent cannot be started, exits in any other way, runs longer than
/// its `timeout`, or is still running when `cancel` completes.
///
/// The program is started directly, without a shell, with only the arguments
/// of the configuration. The whole text that replaces `{prompt}` in them is
/// recorded before the start. Its output goes to `agent.stdout` and `agent.stderr` in
/// the log directory.
///
/// # Errors
///
/// Returns the errors of [`EventStore::record_agent_prompt`] and
/// [`EventStore::change_state`], among them [`Error::TaskStateMismatch`] if the
/// task is not Preparing. A failure of the
/// agent is not an error here: the returned task tells it.
pub async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: AgentRun<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<Task, Error> {
    let prompt = begin(store, &run)?;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    let command = command(&run, &run.agent.args, prompt.as_deref());
    let ended = match run.surroundings().apply(command, "agent") {
        Ok(command) => step::run(supervisor, store, id, command, timeout, cancel).await,
        Err(error) => Err(error),
    };
    finish(store, id, ended, &format!("{timeout:?}"))
}

/// Like [`run`], but starts the agent with its `interactive_args` on a terminal.
/// The clients of `host` see it and type on it, and the agent goes on while there
/// is none. A client can end it with [`Terminal::finish`](crate::terminal::Terminal),
/// which counts as a success whatever the agent exits with.
///
/// The `timeout` of the agent counts only the time without input and output. All
/// that the terminal shows goes to `agent.stdout`. The session ends for the
/// clients after the task has left Running.
///
/// # Errors
///
/// Returns the errors of [`run`].
pub(crate) async fn converse(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: AgentRun<'_>,
    mut host: Host,
    cancel: impl Future<Output = ()>,
) -> Result<Task, Error> {
    let prompt = begin(store, &run)?;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    let command = run.agent.interactive_args().and_then(|args| {
        let command = command(&run, args, prompt.as_deref());
        run.surroundings().apply_on_terminal(command, "agent")
    });
    let ended = match command {
        Ok(command) => {
            step::run_on_terminal(supervisor, store, id, command, &mut host, timeout, cancel).await
        }
        Err(error) => Err(error),
    };
    let waited = format!("{timeout:?} without input or output");
    finish(store, id, ended, &waited)
}

/// Moves the task to Running and returns the whole text for the agent, which is
/// recorded, if it gets one.
fn begin(store: &mut EventStore, run: &AgentRun<'_>) -> Result<Option<String>, Error> {
    let id = run.task.id;
    let change = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationSucceeded,
        "the worktree is ready".to_owned(),
    )?;
    store.change_state(id, change)?;
    let prompt = run.prompt.map(|prompt| run.agent.prompt_for(prompt));
    if let Some(prompt) = &prompt {
        let prompted = AgentPrompted {
            agent: run.agent.name.clone(),
            prompt: prompt.clone(),
        };
        store.record_agent_prompt(id, prompted)?;
    }
    Ok(prompt)
}

/// Moves the Running task `id` on. `waited` says how long an agent that timed out
/// ran.
fn finish(
    store: &mut EventStore,
    id: TaskId,
    ended: Result<Ended, Error>,
    waited: &str,
) -> Result<Task, Error> {
    let (trigger, reason) = match ended {
        Ok(ended) => judge(ended, waited),
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    };
    tracing::info!(task = %id, %trigger, reason, "the agent ended");
    let change = StateChanged::new(TaskState::Running, trigger, reason)?;
    store.change_state(id, change)
}

/// The command of the agent with `args`, in which `prompt` replaces `{prompt}`.
fn command(run: &AgentRun<'_>, args: &[String], prompt: Option<&str>) -> Command {
    let mut command = Command::new(&run.agent.command);
    command.args(args.iter().filter_map(|arg| match prompt {
        Some(prompt) => Some(arg.replace(PROMPT, prompt)),
        None => (!arg.contains(PROMPT)).then(|| arg.clone()),
    }));
    command
}

/// How the agent ended and why.
fn judge(ended: Ended, waited: &str) -> (Trigger, String) {
    let (trigger, reason) = match ended.end {
        // It can exit with code 0 because the daemon told it to end.
        Ok(End::Exited(status)) if status.success() && ended.daemon_stopping => (
            Trigger::AgentFailed,
            "the daemon stopped while the agent ran".to_owned(),
        ),
        Ok(End::Exited(status)) => (
            if status.success() {
                Trigger::AgentSucceeded
            } else {
                Trigger::AgentFailed
            },
            format!("the agent {}", describe_exit(status)),
        ),
        Ok(End::Interrupted) => (
            Trigger::Interrupted,
            "the agent was interrupted by the user".to_owned(),
        ),
        // Its exit code says only how it takes a signal.
        Ok(End::Finished) => (
            Trigger::AgentSucceeded,
            "the user finished the conversation".to_owned(),
        ),
        Ok(End::TimedOut) => (
            Trigger::AgentTimedOut,
            format!("the agent timed out after {waited}"),
        ),
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    };
    match ended.stopped {
        Ok(()) => (trigger, reason),
        Err(error) => {
            // A surviving process could still change what the checks verify.
            let trigger = match trigger {
                Trigger::AgentSucceeded => Trigger::AgentFailed,
                other => other,
            };
            (trigger, format!("{reason}; {}", describe(&error)))
        }
    }
}
