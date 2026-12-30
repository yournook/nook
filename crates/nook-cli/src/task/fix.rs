//! `nook task fix`: what `f` does in the terminal UI, without its dialog.

use nook_client as client;
use nook_client::text::one_line;
use nook_core::records::task::{TaskId, TaskState};
use nook_core::run::fix::Fault;
use nook_core::service::protocol::{Request, Response};
use nook_protocol::dependency;

use crate::Here;

use clap::Args;
use clap::builder::NonEmptyStringValueParser;

/// Let the agent of a task fix what is wrong with it or with its pull request.
///
/// This is what `f` does in the terminal UI. The agent gets the end of the log of each
/// gate that did not pass. Of the pull request, it gets the log of each check that
/// failed, the comments if a review requests changes or if it was closed, and the commit
/// to merge if it conflicts with its base branch. It gets one too if the task conflicts
/// with the last changes of a task that it needs. One fix is for all of it.
///
/// The agent runs in the same worktree and on the same branch, and works alone. Then
/// every check runs. If the task passes, its commit is pushed to the same pull request,
/// or to a new one if that was closed, unless `auto = false` is set.
///
/// Nook asks GitHub again first. The command is refused, and no agent starts, if nothing
/// is wrong that the agent can fix. Use `nook task retry` for a task that you rejected,
/// that ended in an error, or that was dropped.
///
/// Prints what the agent is to fix and returns at once. If no slot is free, the task
/// waits in the queue. Follow it with `nook status`.
#[derive(Debug, Args)]
pub struct FixArgs {
    /// The ID of the task to fix.
    task_id: TaskId,
    /// What to tell the agent after what is wrong. Only this fix gets it, and no later
    /// retry or fix. The logs and comments get only the room that it leaves.
    #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
    prompt: Option<String>,
}

/// Starts the fix and says what it is for, without waiting for the agent.
pub fn fix(here: &mut Here, args: FixArgs) -> anyhow::Result<()> {
    let id = args.task_id;
    let request = Request::PlanFix {
        project: here.name(),
        task: id,
        adds: args.prompt.as_ref().map_or(0, String::len),
    };
    let plan = match here.connection.request(&request)? {
        Response::FixPlan(plan) => plan,
        other => return Err(client::unexpected(other)),
    };
    let faults = plan.faults();
    let wrong: Vec<String> = faults.iter().map(Fault::to_string).collect();
    let wrong = one_line(&wrong.join("; "));
    let prompt = match args.prompt {
        Some(added) => plan.prompt_with(&added),
        None => plan.prompt,
    };
    let task = here.connection.request_task(&Request::FixTask {
        project: here.name(),
        task: id,
        faults,
        prompt,
        as_of: plan.as_of,
        agent: None,
    })?;
    match task.state {
        TaskState::Waiting => {
            let waits = dependency::describe(&task.held_back_by, &task.blocked_by);
            println!("task {id} {waits}, and then its agent fixes: {wrong}");
        }
        TaskState::Queued => println!("queued a fix of task {id}: {wrong}"),
        _ => println!("fixing task {id}: {wrong}"),
    }
    if plan.ignored_comments > 0 {
        println!(
            "comments left out, from people outside the repository: {}",
            plan.ignored_comments
        );
    }
    Ok(())
}
