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
use std::time::Duration;

use tokio::process::Command;

use crate::Error;
use crate::config::{self, PROMPT};
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::{AgentPrompted, StateChanged};
use crate::project::ProjectName;
use crate::step::{self, End, Ended, StepCommand, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskState};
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
    /// [`prompt`](config::Agent::prompt).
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
    let id = run.task.id;
    let change = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationSucceeded,
        "the worktree is ready".to_owned(),
    )?;
    store.change_state(id, change)?;
    let prompt = run.agent.prompt_for(run.prompt);
    let prompted = AgentPrompted {
        agent: run.agent.name.clone(),
        prompt: prompt.clone(),
    };
    store.record_agent_prompt(id, prompted)?;

    let timeout = run.agent.timeout;
    let ended = match command(&run, &prompt) {
        Ok(command) => step::run(supervisor, store, id, command, timeout, cancel).await,
        Err(error) => Err(error),
    };
    let (trigger, reason) = match ended {
        Ok(ended) => judge(ended, timeout),
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    };
    tracing::info!(task = %id, %trigger, reason, "the agent ended");
    let change = StateChanged::new(TaskState::Running, trigger, reason)?;
    store.change_state(id, change)
}

fn command(run: &AgentRun<'_>, prompt: &str) -> Result<StepCommand, Error> {
    let mut command = Command::new(&run.agent.command);
    command.args(run.agent.args.iter().map(|arg| arg.replace(PROMPT, prompt)));
    let surroundings = Surroundings {
        task: run.task,
        project: run.project,
        environment: run.environment,
        logs: run.logs,
        check: None,
    };
    surroundings.apply(command, "agent")
}

/// How the agent ended and why.
fn judge(ended: Ended, timeout: Duration) -> (Trigger, String) {
    let (trigger, reason) = match ended.end {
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
        Ok(End::TimedOut) => (
            Trigger::AgentTimedOut,
            format!("the agent timed out after {timeout:?}"),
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
