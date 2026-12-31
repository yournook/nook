//! How the time of a daemon's start is shared out.
//!
//! A client waits [`START_TIMEOUT`] for the first answer of a daemon that it started. The login
//! shell, the question what runs, and the processes of an earlier daemon can each hang, so they
//! share one end.
//!
//! What the daemon does itself, such as reading its databases, has no limit, as it would be wrong
//! to leave it half done. There is [`ROOM`] for it.

use std::time::Duration;

use tokio::time::Instant;

pub use nook_protocol::start_time::*;

/// Kept of [`START_TIMEOUT`] for everything that is not waited for.
const ROOM: Duration = Duration::from_secs(2);

/// The time that there always is to stop processes, because a slow disk must not be why those of an
/// earlier daemon go on.
const LEAST: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy)]
pub(crate) struct StartTime {
    end: Instant,
}

/// Until when each part of the stop may take, so that none can use up the time of the next one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ToStop {
    // Finding out which of them are still those of the earlier daemon.
    pub(crate) ask: Instant,
    pub(crate) kill: Instant,
    pub(crate) end: Instant,
}

impl StartTime {
    pub(crate) fn begin() -> Self {
        Self {
            end: Instant::now() + START_TIMEOUT.saturating_sub(ROOM),
        }
    }

    pub(crate) fn left_after(self, wait: Duration) -> Duration {
        let end = self.end.saturating_duration_since(Instant::now());
        end.saturating_sub(wait)
    }

    pub(crate) fn to_stop(self) -> ToStop {
        let now = Instant::now();
        let end = self.end.max(now + LEAST);
        let eighth = (end - now) / 8;
        ToStop {
            ask: now + eighth * 4,
            kill: now + eighth * 5,
            end,
        }
    }
}

#[cfg(test)]
mod tests;
