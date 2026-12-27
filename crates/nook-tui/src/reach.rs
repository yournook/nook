//! What the agent of a task can read besides its own project, in the first row of its window.
//! Nearly every task reads only its own project, and then there is no such row.

use nook_client::text::one_line;
use nook_core::reach::ReposGiven;
use nook_core::status::TaskDetails;
use nook_core::task::Task;
use ratatui::layout::Rect;

use crate::text::{fit, width};
use crate::theme::Hue;
use crate::ui::{Area as _, Ui};

/// What the last agent started without and why, if it is so.
pub(crate) fn missing(details: &TaskDetails) -> Option<String> {
    let last = details.agent_runs.last()?.repositories.as_ref();
    last.and_then(ReposGiven::describe_missing)
}

/// Draws what the agent of `task` reads in the first row of `body`, and takes that row, if there
/// is something to say and more in `body` than the rows of every window. `missing` is from
/// [`missing`].
pub(crate) fn take_line(ui: &mut Ui<'_>, body: &mut Rect, task: &Task, missing: Option<&str>) {
    let Some(reach) = &task.reach else { return };
    // The steps, the status, and the two last rows.
    if body.height <= 4 {
        return;
    }
    let theme = ui.theme();
    let mut row = body.take_top(1).inset();
    let reads = format!("reads {}", one_line(&reach.describe()));
    let Some(missing) = missing.map(one_line) else {
        ui.put(row, &reads, theme.fg(Hue::Text));
        return;
    };
    // What is missing gets what it needs, up to half of the row, however many projects there are.
    let columns = usize::from(row.width);
    let needed = width(" · ") + width(&missing);
    let reads = fit(&reads, columns.saturating_sub(needed).max(columns / 2));
    ui.put_next(&mut row, &reads, theme.fg(Hue::Text));
    ui.put_next(&mut row, " ·", theme.fg(Hue::Dim));
    row.take_left(1);
    ui.put(row, &missing, theme.fg(Hue::Yellow));
}

#[cfg(test)]
mod tests;
