//! `nook task history`: print when and why a task stopped and started again.

use std::io;
use std::time::SystemTime;

use clap::Args;
use nook_client as client;
use nook_client::clock::{Now, TimeZone};
use nook_client::text::one_line;
use nook_core::protocol::{Request, Response};
use nook_core::task::TaskId;
use nook_core::timeline::Timeline;
use rustix::termios::tcgetwinsize;
use serde::Serialize;
use unicode_width::UnicodeWidthStr as _;

use crate::{Here, status, terminal};

/// Up to this width of the terminal, the reason of an entry is on a line of its own.
const NARROW: usize = 60;

/// The columns before the sign: a time of day, and a gap.
const TIME: usize = 7;

/// The columns before the reason: those of the time, the sign, the word, and its gaps.
const REASON: usize = 21;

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
    let request = Request::ShowHistory {
        project: here.name(),
        task: id,
    };
    let history = match here.connection.request(&request)? {
        Response::TaskHistory(history) => history,
        other => return Err(client::unexpected(other)),
    };
    if args.json {
        let history = &history;
        let printed = Printed { task: id, history };
        return terminal::print(&status::to_json(&here.project, printed)?);
    }
    let now = Now {
        at: SystemTime::now(),
        zone: &TimeZone::system(),
    };
    terminal::print(&text(id, &history, now, width()))
}

/// How wide the terminal is, or `None` if the output is none.
fn width() -> Option<usize> {
    let size = tcgetwinsize(io::stdout()).ok()?;
    (size.ws_col > 0).then_some(size.ws_col.into())
}

/// The `history` of the task `id`, for a terminal of `width`. Nothing is cut in a narrow one.
fn text(id: TaskId, history: &Timeline, now: Now<'_>, width: Option<usize>) -> String {
    if history.entries.is_empty() {
        return format!("task {id} has never stopped\n");
    }
    let mut lines = Vec::new();
    if history.left_out > 0 {
        lines.push(format!(
            "older entries that are not shown: {}",
            history.left_out
        ));
    }
    let is_narrow = width.is_some_and(|width| width <= NARROW);
    let mut last_day = now.day_and_time(now.at).map(|(day, _)| day);
    for entry in &history.entries {
        let (day, time) = now.day_and_time(entry.at).unzip();
        if day != last_day {
            lines.push(
                day.clone()
                    .unwrap_or_else(|| "on an unknown day".to_owned()),
            );
            last_day = day;
        }
        let time = time.unwrap_or_else(|| "--:--".to_owned());
        let begin = format!("{time}  {} {}", entry.what.sign(), entry.what.word());
        match &entry.reason {
            None => lines.push(begin),
            Some(reason) if is_narrow => {
                lines.push(begin);
                put(&mut lines, &" ".repeat(TIME), reason, width);
            }
            Some(reason) => put(&mut lines, &format!("{begin:<REASON$}"), reason, width),
        }
        if let Some(told) = &entry.told {
            let begin = format!("{}told: ", " ".repeat(TIME));
            put(&mut lines, &begin, told, width);
        }
    }
    lines.join("\n") + "\n"
}

/// Adds `text` after `begin` to `lines`, broken between words where a line gets wider than `width`.
/// The lines after the first one begin below the text. A longer word is left to the terminal.
fn put(lines: &mut Vec<String>, begin: &str, text: &str, width: Option<usize>) {
    let mut line = begin.to_owned();
    let mut is_empty = true;
    for word in one_line(text).split(' ') {
        let is_too_wide = width.is_some_and(|width| line.width() + 1 + word.width() > width);
        if !is_empty && is_too_wide {
            lines.push(line);
            line = " ".repeat(begin.width());
        } else if !is_empty {
            line.push(' ');
        }
        line.push_str(word);
        is_empty = false;
    }
    lines.push(line);
}

#[cfg(test)]
mod tests;
