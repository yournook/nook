//! `nook task history`: print when and why a task stopped and started again.

use std::io;
use std::time::SystemTime;

use clap::Args;
use nook_client::clock::{Now, TimeZone};
use nook_client::history::{Line, Room, of_task};
use nook_core::records::task::TaskId;
use nook_core::records::timeline::Timeline;
use rustix::termios::tcgetwinsize;
use serde::Serialize;

use crate::{Here, status, terminal};

/// Up to this width of the terminal, the reason of an entry is on a line of its own.
const NARROW: usize = 60;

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
    let now = Now {
        at: SystemTime::now(),
        zone: &TimeZone::system(),
    };
    terminal::print(&joined(&of_task(id, &history, now, room(width()))))
}

/// How wide the terminal is, or `None` if the output is none.
fn width() -> Option<usize> {
    let size = tcgetwinsize(io::stdout()).ok()?;
    (size.ws_col > 0).then_some(size.ws_col.into())
}

/// The place in a terminal of `width`.
fn room(width: Option<usize>) -> Room {
    Room {
        columns: width,
        is_narrow: width.is_some_and(|width| width <= NARROW),
    }
}

/// The text of `lines`.
fn joined(lines: &[Line]) -> String {
    let lines = lines.iter().flat_map(|line| [line.text.as_str(), "\n"]);
    lines.collect()
}

#[cfg(test)]
mod tests;
