//! How often the screen is drawn while an agent prints without a pause.

use std::time::{Duration, Instant};

use nook_protocol::protocol::Response;

use crate::Message;
use crate::app::Update;

/// Most screens show no more than 60 pictures in a second.
const OUTPUT_PAUSE: Duration = Duration::from_millis(16);

/// Only the output of an agent has to wait. Everything else is drawn at once, except that the
/// daemon tells of each output, too, which is as often.
#[derive(Debug)]
pub(crate) struct Pace {
    next: Instant,
    /// Whether nothing but output came last.
    only_output: bool,
}

impl Pace {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            next: now,
            only_output: false,
        }
    }

    /// No message means that the time to wait is over, or that it is time to draw for another
    /// reason.
    pub(crate) fn hold(&mut self, messages: &[Message], now: Instant) -> Duration {
        let is_output = |message: &Message| {
            matches!(
                message,
                Message::Session(_) | Message::Daemon(_, Update::Message(Response::Activity(_)))
            )
        };
        self.only_output = messages.iter().all(is_output);
        if messages.is_empty() || !self.only_output {
            return Duration::ZERO;
        }
        self.next.saturating_duration_since(now)
    }

    /// After the drawing of a key the next output is drawn at once, because it may be what the
    /// agent shows for the key.
    pub(crate) fn drawn(&mut self, now: Instant) {
        self.next = if self.only_output {
            now + OUTPUT_PAUSE
        } else {
            now
        };
    }
}

#[cfg(test)]
mod tests;
