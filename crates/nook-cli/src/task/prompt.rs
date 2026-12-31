//! `nook task prompt`: what a person writes for a task that no agent works on yet.

use clap::Args;
use nook_core::records::next_start::StartReason;
use nook_core::records::prompt::{NewPrompt, PromptEdit};
use nook_core::records::status::TaskReport;
use nook_core::records::task::TaskId;
use nook_core::service::protocol::Request;

use super::change::now;
use crate::Here;

/// Change what a task is asked before it starts, or add to what it is told when nook starts it
/// again by itself.
///
/// Which of the two it is depends on the task, and the command says what it did:
///
/// A task that is waiting or queued and has not started is asked PROMPT instead of what it was
/// asked before. It keeps its place in the queue. For a task from an issue on GitHub, the issue
/// stays as it is, and a later change of its text does not replace yours.
///
/// A task that nook retries by itself, see `[retry]` in nook.toml, gets PROMPT with its next
/// retry, after what you asked for before. So does one that nook resumes once the limit of its
/// plan is over. Neither starts earlier. If you resume, retry, or fix the task before that,
/// PROMPT goes with that run instead.
///
/// It is refused, and nothing changes, if the agent has started already. For a task that has
/// stopped and that nook does not start by itself, use `nook task resume --or-retry`.
#[derive(Debug, Args)]
pub struct PromptArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// The text. It can have several lines. An empty one is only for a conversation that has
    /// not started: its agent then waits for what you type.
    prompt: String,
}

/// Records the text and says what it does.
pub fn prompt(here: &mut Here, args: PromptArgs) -> anyhow::Result<()> {
    let PromptArgs {
        task_id: id,
        prompt,
    } = args;
    let task = here.connection.request_task(&Request::EditPrompt {
        project: here.name(),
        task: id,
        new: NewPrompt {
            text: prompt,
            expects: None,
        },
    })?;
    println!("{}", said(&task));
    Ok(())
}

/// What the text did to `task`, which took it.
fn said(task: &TaskReport) -> String {
    let id = task.id;
    let is_resume = task.started_by_nook() == Some(StartReason::LimitOver);
    let start = if is_resume {
        "resume after the limit"
    } else {
        "automatic retry"
    };
    if !task.state.is_pending() {
        return format!("added to what the next {start} of task {id} is told");
    }
    let now = now(task);
    match task.took_text() {
        PromptEdit::Change => format!("changed what task {id} is asked, which {now}"),
        PromptEdit::Add => {
            format!("added to what the {start} of task {id} is told, which {now}")
        }
    }
}
