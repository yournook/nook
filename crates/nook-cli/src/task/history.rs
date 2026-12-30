//! `nook task history`: print when and why a task stopped and started again.

use clap::Args;
use nook_client::history::of_task;
use nook_core::records::task::TaskId;
use nook_core::records::timeline::Timeline;
use serde::Serialize;

use crate::{Here, history, status, terminal};

/// Print when and why a task stopped and started again.
///
/// One line for each stop and each start, the oldest first: which gate failed or
/// what else stopped the task, whether you or Nook started it again and why, and
/// how its gates and you decided. Below a start is what the agent was told then,
/// if that was new. The first start has no line.
///
/// The times are those of this machine. A line with the day comes first if that is
/// not today, and again each time that the day changes. Only the last 200 entries
/// are shown. `nook status` shows what the task is now, and `nook task log` what
/// its steps printed.
#[derive(Debug, Args)]
pub struct HistoryArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// Print JSON for scripts instead of text.
    #[arg(long)]
    json: bool,
}

/// What `--json` prints.
#[derive(Serialize)]
struct Printed<'a> {
    task: TaskId,
    #[serde(flatten)]
    history: &'a Timeline,
}

/// Prints the history of the task.
pub fn history(here: &mut Here, args: &HistoryArgs) -> anyhow::Result<()> {
    let id = args.task_id;
    let project = here.name();
    let history = here.connection.task_history(project, id, || true)?;
    if args.json {
        let history = &history;
        let printed = Printed { task: id, history };
        return terminal::print(&status::to_json(&here.project, printed)?);
    }
    history::print(|now, room| of_task(id, &history, now, room))
}

#[cfg(test)]
mod tests;
