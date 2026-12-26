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
mod tests {
    use nook_core::task::TaskState;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use super::{missing, take_line};
    use crate::fixtures::*;
    use crate::theme::Scheme;

    /// What is drawn for a task that reads the projects `labels` in a body of `size`, and the
    /// height that is left.
    fn drawn(labels: &[&str], missing: Option<&str>, (width, height): (u16, u16)) -> (String, u16) {
        let mut task = task(11, TaskState::Passed, "every check passed", 60);
        task.reach = (!labels.is_empty()).then(|| reach(labels));
        let app = app(Scheme::Dark, vec![task.clone()]);
        let area = Rect::new(0, 0, width, height);
        let (mut buffer, mut body) = (Buffer::empty(area), area);
        draw_in(&mut buffer, app.look(), |ui| {
            take_line(ui, &mut body, &task, missing);
        });
        (text(&buffer).trim().to_owned(), body.height)
    }

    #[test]
    fn the_row_is_left_out_if_the_window_has_only_its_own_rows() {
        let without = Some("without web");
        assert_eq!(drawn(&[], without, (60, 5)), (String::new(), 5));
        let two = ["app", "api"];
        let reads = "reads app, api · from the agent of shop · without web";
        assert_eq!(drawn(&two, without, (60, 5)), (reads.to_owned(), 4));
        assert_eq!(drawn(&two, without, (60, 4)), (String::new(), 4));
    }

    #[test]
    fn many_projects_leave_room_for_what_is_missing() {
        // Without the space at each end, the row has 40 columns.
        let many = ["one", "two", "three", "four", "five"];
        for (missing, row) in [
            ("without web", "reads one, two, three, fo… · without web"),
            (
                "without web: it was removed from Nook",
                "reads one, two, thr… · without web: it …",
            ),
        ] {
            assert_eq!(drawn(&many, Some(missing), (42, 5)).0, row);
        }
    }

    #[test]
    fn only_the_last_run_says_what_the_agent_started_without() {
        let task = task(11, TaskState::Passed, "every check passed", 60);
        let mut details = results(&task).details;
        assert_eq!(missing(&details), None);
        details.agent_runs[0].repositories = Some(without_web());
        let web = "without web: it was removed from Nook";
        assert_eq!(missing(&details).as_deref(), Some(web));
        let mut last = details.agent_runs[0].clone();
        last.repositories.as_mut().unwrap().missing.clear();
        details.agent_runs.push(last);
        assert_eq!(missing(&details), None);
    }
}
