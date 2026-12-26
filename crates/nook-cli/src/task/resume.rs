//! `nook task resume`: the agent of a task goes on in the conversation that it had.

use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use nook_core::dependency;
use nook_core::protocol::Request;
use nook_core::task::{TaskId, TaskState};

use crate::Here;

/// Let the agent of a task go on where it stopped, in the same conversation.
///
/// The agent remembers what was said and done. Use it after an interruption, after a limit of
/// your plan, or for a small correction. `nook task retry` starts a new conversation instead,
/// for example to change the approach. Both keep the changes, the worktree, and the branch, and
/// after both every check runs again.
///
/// A task that failed, ended in an error, needs review, passed, or was dropped can be resumed.
/// This works with Claude Code, and with Codex if Nook knows the conversation. It is refused,
/// and nothing changes, if the agent cannot go on. The error says why, and `nook status` says it
/// before. With `--or-retry`, the task is then retried instead.
///
/// If the agent has lost the conversation by the time it starts, the task fails and asks you
/// whether to retry it. With `--or-retry`, the agent then starts a new conversation at once,
/// unless you talk to it.
///
/// Returns at once. If no slot is free, the task waits in the queue. Follow it with
/// `nook status`. A task that `nook run --interactive` started is interactive again: talk to
/// the agent with `nook task attach`.
#[derive(Debug, Args)]
pub struct ResumeArgs {
    /// The ID of the task to resume.
    task_id: TaskId,
    /// What to tell the agent [default: to go on, or what you wrote last if no agent got it
    /// yet].
    #[arg(value_parser = NonEmptyStringValueParser::new())]
    prompt: Option<String>,
    /// If the task cannot be resumed, retry it. It says which of the two it did.
    ///
    /// The agent then starts a new conversation and gets everything that you asked for so far,
    /// with PROMPT at the end. Without PROMPT, `nook task retry` can leave out what you asked
    /// for after the first time, and this does not.
    #[arg(long)]
    or_retry: bool,
}

/// Resumes the task, or retries it if the user wants that, and says where it is now.
pub fn resume(here: &mut Here, args: ResumeArgs) -> anyhow::Result<()> {
    let id = args.task_id;
    let task = here.connection.request_task(&Request::ResumeTask {
        project: here.name(),
        task: id,
        prompt: args.prompt,
        or_retry: args.or_retry,
    })?;
    let is_resumed = if args.or_retry {
        // The daemon has taken it, so it is no failure if it cannot be asked now.
        let runs = here.details(id).ok().map(|details| details.agent_runs);
        runs.and_then(|runs| Some(runs.last()?.resumed))
    } else {
        Some(true)
    };
    let waits = dependency::describe(&task.held_back_by, &task.blocked_by);
    println!("{}", says(id, task.state, &waits, is_resumed));
    Ok(())
}

/// What the user is told about the task `id`, which is in `state` now and `waits` if that is
/// Waiting. `is_resumed` is `None` if nobody knows whether it was resumed or retried.
fn says(id: TaskId, state: TaskState, waits: &str, is_resumed: Option<bool>) -> String {
    match (state, is_resumed) {
        (TaskState::Waiting, Some(true)) => format!("task {id} {waits}, and then goes on"),
        (TaskState::Waiting, Some(false)) => format!(
            "task {id} cannot be resumed; it {waits}, and then runs again in a new conversation"
        ),
        (TaskState::Queued, Some(true)) => format!("queued task {id}, which then goes on"),
        (TaskState::Queued, Some(false)) => {
            format!("task {id} cannot be resumed; queued it for a retry in a new conversation")
        }
        (_, Some(true)) => format!("resuming task {id}"),
        (_, Some(false)) => {
            format!("task {id} cannot be resumed; retrying it in a new conversation")
        }
        (_, None) => format!(
            "task {id} runs again, but the daemon could not say whether it was resumed or retried"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{TaskId, TaskState, says};

    #[test]
    fn a_task_that_runs_again_is_no_failure_if_nobody_can_say_how() {
        let id = TaskId::new(1).unwrap();
        let expected =
            "task 1 runs again, but the daemon could not say whether it was resumed or retried";
        for state in [TaskState::Preparing, TaskState::Queued, TaskState::Waiting] {
            assert_eq!(says(id, state, "waits for task 2", None), expected);
        }
    }
}
