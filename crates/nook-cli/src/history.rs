//! What `nook task history` and `nook project history` share.

use std::io;
use std::time::SystemTime;

use nook_client::clock::{Now, TimeZone};
use nook_client::history::{Line, Room};
use rustix::termios::tcgetwinsize;

use crate::terminal;

/// Up to this width of the terminal, the reason of an entry is on a line of its own.
const NARROW: usize = 60;

/// Prints the `lines` of a history for the terminal as it is now.
pub fn print(lines: impl FnOnce(Now<'_>, Room) -> Vec<Line>) -> anyhow::Result<()> {
    let now = Now {
        at: SystemTime::now(),
        zone: &TimeZone::system(),
    };
    terminal::print(&joined(&lines(now, room(width()))))
}

/// How wide the terminal is, or `None` if the output is none.
fn width() -> Option<usize> {
    let size = tcgetwinsize(io::stdout()).ok()?;
    (size.ws_col > 0).then_some(size.ws_col.into())
}

/// The place in a terminal of `width`.
pub fn room(width: Option<usize>) -> Room {
    Room {
        columns: width,
        is_narrow: width.is_some_and(|width| width <= NARROW),
    }
}

/// The text of `lines`.
pub fn joined(lines: &[Line]) -> String {
    let lines = lines.iter().flat_map(|line| [line.text.as_str(), "\n"]);
    lines.collect()
}
