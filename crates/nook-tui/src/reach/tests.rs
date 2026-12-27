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
