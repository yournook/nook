//! `nook task approve` and `nook task reject`: decide about a task that needs review.

use clap::builder::{NonEmptyStringValueParser, TypedValueParser};
use clap::{Args, value_parser};
use nook_client as client;
use nook_core::event::Verdict;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{DecideTask, Request, Response};
use nook_core::task::TaskId;

use crate::current_project;

/// Approve a task that needs review, so that it passes.
///
/// One decision covers the whole task, with every signal it has. Nook
/// records that you approved it, with your reason if you give one, and the
/// commit that the checks ran against. If the agent left a note for you, this says
/// that you have read it.
///
/// Approving merges nothing. It is refused if the task branch no longer
/// points to the commit that was checked.
#[derive(Debug, Args)]
pub struct ApproveArgs {
    /// The ID of the task to approve.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// Why you approve the task.
    #[arg(long, value_parser = NonEmptyStringValueParser::new())]
    reason: Option<String>,
}

/// Reject a task that needs review, so that it fails.
///
/// One decision covers the whole task, with every signal it has. Nook
/// records that you rejected it, with your reason, and the commit that the
/// checks ran against.
///
/// A rejected task is Failed and keeps its worktree and branch, until you
/// retry, drop, or clean it.
#[derive(Debug, Args)]
pub struct RejectArgs {
    /// The ID of the task to reject.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// Why you reject the task.
    #[arg(long, required = true, value_parser = NonEmptyStringValueParser::new())]
    reason: String,
}

pub fn approve(ApproveArgs { task_id, reason }: ApproveArgs) -> anyhow::Result<()> {
    decide(task_id, Verdict::Approved { reason })
}

pub fn reject(RejectArgs { task_id, reason }: RejectArgs) -> anyhow::Result<()> {
    decide(task_id, Verdict::Rejected { reason })
}

/// Records the decision `verdict` about the task `id` of the project of the
/// current directory and says which it was.
fn decide(id: TaskId, verdict: Verdict) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let word = match verdict {
        Verdict::Approved { .. } => "approved",
        Verdict::Rejected { .. } => "rejected",
    };
    let request = Request::DecideTask(DecideTask {
        project,
        task: id,
        run: None,
        verdict,
    });
    match client::connect(&nook)?.request(&request)? {
        Response::TaskDecided(_) => {
            println!("{word} task {id}");
            Ok(())
        }
        other => Err(client::unexpected(other)),
    }
}
