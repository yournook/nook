//! Keeping Nook from merging a task by itself, or letting it again.

use clap::Args;
use nook_client::text::one_line;
use nook_core::records::task::{Seen, TaskId};
use nook_core::service::protocol::Request;
use nook_protocol::pull_request::{MergeHold, Merger};
use nook_protocol::status::TaskReport;

use crate::Here;

/// Keep nook from merging the pull request of a task by itself.
///
/// nook merges by itself only if both nook.toml and ~/.nook/nook.toml have `auto_merge = true`
/// below `[pull_request]`. After this command, the task waits for you instead, and
/// `nook task merge` merges it. It can also be held before it has a pull request.
///
/// A merge that nook has asked GitHub for already can still come, such as from a merge queue.
/// The command says so then.
///
/// nook also holds a task back by itself, for example if somebody changed its files by hand.
/// `nook status <task-id>` says why. `--release` ends all of that.
#[derive(Debug, Args)]
pub struct HoldMergeArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// Let nook merge the task again, and print everything that held it back. Look at the
    /// changes first: nook asks nobody again. If something new holds the task back by then,
    /// that stays, and nook says so.
    #[arg(long)]
    release: bool,
}

pub fn hold_merge(here: &mut Here, args: &HoldMergeArgs) -> anyhow::Result<()> {
    let (project, task) = (here.name(), args.task_id);
    if !args.release {
        let now = here.connection.request_task(&Request::HoldMerge {
            project,
            task,
            run: None,
            held: true,
            shown: Vec::new(),
        })?;
        println!("{}", held(&now));
        return Ok(());
    }
    let now = here.recorded(task)?;
    let seen = Seen {
        task,
        run: Some(now.runs),
    };
    let shown = now.task.merge.holds;
    let request = Request::release_merge(project, seen, &shown);
    let now = here.connection.request_task(&request)?;
    println!("{}{}", ends(task, &shown), released(&now));
    Ok(())
}

fn held(now: &TaskReport) -> String {
    let id = now.id;
    match &now.merge.merger {
        Some(merger) if merger.is_held_too_late() => {
            format!("held task {id} back: {}", one_line(&merger.to_string()))
        }
        Some(_) => format!(
            "task {id} waits for you to merge it, and `nook task hold-merge {id} --release` lets \
             nook do it again"
        ),
        None => format!(
            "held task {id} back, also if the settings ask nook to merge it later; they do not now"
        ),
    }
}

/// Each reason is on a line of its own.
fn ends(task: TaskId, holds: &[MergeHold]) -> String {
    if holds.is_empty() {
        return format!("nothing holds task {task} back\n");
    }
    format!("task {task} waited for you because{}\n", lines(holds))
}

fn lines(holds: &[MergeHold]) -> String {
    let mut lines = String::new();
    for hold in holds {
        lines += "\n  ";
        lines += &one_line(&hold.why().to_string());
    }
    lines
}

fn released(now: &TaskReport) -> String {
    let id = now.id;
    let holds = &now.merge.holds;
    if !holds.is_empty() {
        let whys = lines(holds);
        return format!(
            "something new holds task {id} back by now, so it still waits for you{whys}"
        );
    }
    let merger = now.merge.merger.as_ref().map(Merger::to_string);
    let merger = merger.map(|merger| one_line(&merger));
    let merger = merger
        .as_deref()
        .unwrap_or("the settings do not ask nook to merge it");
    format!("task {id}: {merger}")
}

#[cfg(test)]
mod tests;
