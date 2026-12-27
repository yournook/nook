//! The mark that turns while something runs, and how long it has been running.
//!
//! Both follow from the time of the drawing alone. So all marks of a drawing are the
//! same, and a drawing of a given time is always the same.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_client::text::age;

/// How long the mark stays as it is. It goes around once a second.
const STEP: Duration = Duration::from_millis(100);

/// What the mark goes through. Each is one cell wide.
pub(crate) const TURN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The mark of what runs while the motion is turned off.
const AT_REST: &str = "▸";

/// The mark in front of something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// It is always this one.
    Still(&'static str),
    /// Nook runs it now, so the mark turns.
    Runs,
}

/// What moves in a drawing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Motion {
    /// The time of the drawing.
    pub(crate) now: SystemTime,
    /// Whether the mark of what runs turns.
    pub(crate) is_on: bool,
}

impl Motion {
    /// How `mark` is drawn now.
    pub(crate) fn symbol(self, mark: Mark) -> &'static str {
        match mark {
            Mark::Still(symbol) => symbol,
            Mark::Runs if self.is_on => {
                let steps = self.since_epoch().as_millis() / STEP.as_millis();
                let at = steps % TURN.len() as u128;
                usize::try_from(at).map_or(AT_REST, |at| TURN[at])
            }
            Mark::Runs => AT_REST,
        }
    }

    /// How long it is until the mark of what runs is another one.
    pub(crate) fn next_turn(self) -> Duration {
        let into_the_step = self.since_epoch().as_nanos() % STEP.as_nanos();
        let into_the_step = u64::try_from(into_the_step).unwrap_or(0);
        STEP.saturating_sub(Duration::from_nanos(into_the_step))
    }

    /// How long something has been running that began at `since`: `45s`, `1m 20s`, or
    /// `1h 5m`. A time in the future is `0s`.
    pub(crate) fn running_for(self, since: SystemTime) -> String {
        let seconds = self
            .now
            .duration_since(since)
            .map_or(0, |ago| ago.as_secs());
        match seconds {
            0..60 => format!("{seconds}s"),
            60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
            _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
        }
    }

    /// How long ago something was found out, such as `3m ago`.
    pub(crate) fn ago(self, since: SystemTime) -> String {
        format!("{} ago", age(since, self.now))
    }

    fn since_epoch(self) -> Duration {
        self.now.duration_since(UNIX_EPOCH).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests;
