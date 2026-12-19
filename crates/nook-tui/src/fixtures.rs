//! Tasks and screens for the tests.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_core::event::CheckStarted;
use nook_core::protocol::Response;
use nook_core::status::TaskReport;
use nook_core::subscription::{Slots, TaskOverview};
use nook_core::task::{TaskId, TaskState};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use crate::app::{App, Update};
use crate::theme::Scheme;
use crate::view::draw;

/// The time of every drawing in the tests.
pub(crate) fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(500_000)
}

/// A task that has been in its state for `seconds`.
pub(crate) fn task(id: u64, state: TaskState, reason: &str, seconds: u64) -> TaskOverview {
    TaskOverview {
        task: TaskReport {
            id: TaskId::new(id).unwrap(),
            branch: format!("nook/{id}"),
            state,
            reason: reason.to_owned(),
        },
        prompt: Some(format!("Task number {id}\nwith a second line")),
        state_since: now() - Duration::from_secs(seconds),
        previous_state: None,
        running_check: None,
    }
}

pub(crate) fn verifying(id: u64, gate: (u32, u32, &str), seconds: u64) -> TaskOverview {
    TaskOverview {
        running_check: Some(CheckStarted {
            name: gate.2.to_owned(),
            number: gate.0,
            total: gate.1,
        }),
        previous_state: Some(TaskState::Running),
        ..task(id, TaskState::Verifying, "the agent exited", seconds)
    }
}

/// An app that has the `tasks`, as after a snapshot.
pub(crate) fn app(scheme: Scheme, tasks: Vec<TaskOverview>) -> App {
    let mut app = App::new("app", scheme);
    app.daemon(Update::Message(Response::Snapshot { seq: 1, tasks }));
    app.daemon(Update::Message(Response::Slots(Slots {
        max_parallel: std::num::NonZeroUsize::new(4),
        used: 0,
    })));
    app
}

/// Draws the app on a screen of `width` and `height`.
pub(crate) fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(app, now(), frame)).unwrap();
    terminal.backend().buffer().clone()
}

/// The text of the screen, one line per row without the spaces at its end.
pub(crate) fn text(buffer: &Buffer) -> String {
    let mut lines = Vec::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        let mut covered = 0;
        for x in 0..buffer.area.width {
            // The cells after a wide character belong to it.
            if covered > 0 {
                covered -= 1;
                continue;
            }
            let symbol = buffer[(x, y)].symbol();
            covered = unicode_width::UnicodeWidthStr::width(symbol).saturating_sub(1);
            line.push_str(symbol);
        }
        lines.push(line.trim_end().to_owned());
    }
    lines.join("\n")
}
