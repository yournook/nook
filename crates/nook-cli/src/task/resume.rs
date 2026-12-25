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
/// So far, this works with Claude Code only. It is refused, and nothing changes, if the agent
/// cannot go on. The error says why, and `nook status` says it before.
///
/// If the agent has lost the conversation by the time it starts, the task fails and asks you
/// whether to retry it.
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
}

/// Resumes the task and says where it is now.
pub fn resume(here: &mut Here, args: ResumeArgs) -> anyhow::Result<()> {
    let id = args.task_id;
    let task = here.connection.request_task(&Request::ResumeTask {
        project: here.name(),
        task: id,
        prompt: args.prompt,
    })?;
    match task.state {
        TaskState::Waiting => {
            let waits = dependency::describe(&task.held_back_by, &task.blocked_by);
            println!("task {id} {waits}, and then goes on");
        }
        TaskState::Queued => println!("queued task {id}, which then goes on"),
        _ => println!("resuming task {id}"),
    }
    Ok(())
}
