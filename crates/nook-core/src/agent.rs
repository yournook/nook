//! Running the coding agent of a task.
//!
//! The agent runs non-interactively, as the leader of its own process group in
//! the task's worktree. Its exit code decides only whether the task goes on to
//! Verifying. Whether the work is good is for the checks to say.
//!
//! However the agent ends, its whole process group is stopped before the task
//! leaves Running. A process that the agent left in the background could
//! otherwise change the worktree while it is committed and checked.

use std::path::Path;

use tokio::process::Command;
use tokio::time::sleep;

use crate::Error;
use crate::config;
use crate::daemon::{Spawned, Supervisor};
use crate::environment::{Environment, TaskVariables};
use crate::error::{describe, describe_exit};
use crate::event::StateChanged;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task::{Task, TaskState};
use crate::task_log::{self, Trimmer};
use crate::transition::Trigger;

/// Replaced by the task prompt in each of `agent.args`.
const PROMPT: &str = "{prompt}";

/// One run of an agent.
#[derive(Debug, Clone, Copy)]
pub struct AgentRun<'a> {
    /// The task, which must be Preparing and have a prepared worktree.
    pub task: &'a Task,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The agent to run.
    pub agent: &'a config::Agent,
    /// What the agent is asked to do.
    pub prompt: &'a str,
    /// The environment of the project, with its `[env]` applied.
    pub environment: &'a Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
}

/// Runs the agent of a prepared task to its end and returns the task, which is
/// then Verifying or Error.
///
/// The task moves to Running, and then to Verifying if the agent exits with
/// code 0. It moves to Error, with the reason, if a log cannot be opened, the
/// agent cannot be started, exits in any other way, runs longer than
/// `agent.timeout`, or is still running when `cancel` completes.
///
/// The program is started directly, without a shell, with only the arguments
/// of the configuration. Its output goes to `agent.stdout` and `agent.stderr` in
/// the log directory.
///
/// # Errors
///
/// Returns the errors of [`EventStore::change_state`], among them
/// [`Error::TaskStateMismatch`] if the task is not Preparing. A failure of the
/// agent is not an error here: the returned task tells it.
pub async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: AgentRun<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<Task, Error> {
    let id = run.task.id;
    let change = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationSucceeded,
        "the worktree is ready".to_owned(),
    )?;
    store.change_state(id, change)?;

    let spawned = match command(&run) {
        Ok((command, trimmer)) => supervisor
            .spawn_for_task(store, id, command)
            .await
            .map(|spawned| (spawned, trimmer)),
        Err(error) => Err(error),
    };
    let (trigger, reason) = match spawned {
        Ok((spawned, trimmer)) => {
            tracing::info!(task = %id, pgid = spawned.pgid, "started the agent");
            supervise(supervisor, spawned, trimmer, run.agent, cancel).await
        }
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    };
    tracing::info!(task = %id, %trigger, reason, "the agent ended");
    let change = StateChanged::new(TaskState::Running, trigger, reason)?;
    store.change_state(id, change)
}

fn command(run: &AgentRun<'_>) -> Result<(Command, Trimmer), Error> {
    let mut command = Command::new(&run.agent.command);
    command
        .args(
            run.agent
                .args
                .iter()
                .map(|arg| arg.replace(PROMPT, run.prompt)),
        )
        .current_dir(&run.task.worktree);
    let trimmer = task_log::redirect(&mut command, run.logs, "agent")?;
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

/// Waits for the agent to exit, time out, or be cancelled, then stops what is
/// left of its process group and trims its logs for the last time. Returns how
/// the agent ended and why.
async fn supervise(
    supervisor: &Supervisor,
    spawned: Spawned,
    trimmer: Trimmer,
    agent: &config::Agent,
    cancel: impl Future<Output = ()>,
) -> (Trigger, String) {
    let pgid = spawned.pgid;
    let (trigger, reason) = tokio::select! {
        // An agent that has exited is judged by its exit code, even if the
        // timeout or a cancel request arrives at the same moment.
        biased;
        exit = spawned.wait() => match exit {
            Ok(status) => (
                if status.success() { Trigger::AgentSucceeded } else { Trigger::AgentFailed },
                format!("the agent {}", describe_exit(status)),
            ),
            Err(error) => (Trigger::AgentFailed, describe(&error)),
        },
        () = cancel => (
            Trigger::Interrupted,
            "the agent was interrupted by the user".to_owned(),
        ),
        () = sleep(agent.timeout) => (
            Trigger::AgentTimedOut,
            format!("the agent timed out after {:?}", agent.timeout),
        ),
    };
    let stopped = supervisor.stop(pgid).await;
    trimmer.finish().await;
    match stopped {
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
