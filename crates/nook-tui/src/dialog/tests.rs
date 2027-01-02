use nook_protocol::task::TaskState;

use super::*;
use crate::fixtures::{app, draw_in, task, text};
use crate::motion::Mark;
use crate::theme::Scheme;

use ratatui::buffer::Buffer;

#[test]
fn a_long_reason_ends_one_column_before_the_end_of_the_status_line() {
    let app = app(Scheme::Plain, vec![task(1, TaskState::Passed, "", 1)]);
    let row = Rect::new(0, 0, 30, 1);
    let mut buffer = Buffer::empty(row);
    let head = Head {
        title: Title {
            overview: &task(1, TaskState::Passed, "", 1),
            project: None,
            place: String::new(),
            run: None,
            hue: Hue::Green,
        },
        status: Status {
            mark: Mark::Still("✓"),
            name: "ready".to_owned(),
            more: "a".repeat(40),
            next: String::new(),
        },
        status_hue: Hue::Green,
        next: None,
    };
    draw_in(&mut buffer, app.look(), |ui| status_line(ui, row, &head));
    let said = format!("{}…", "a".repeat(18));
    assert_eq!(text(&buffer).trim_end(), format!(" ✓ ready  {said}"));
}
