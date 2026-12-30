//! Whose turn it is in a conversation with an agent.

use std::time::{Duration, SystemTime};

/// How long an agent that works can be quiet. While it works, it moves its screen more
/// often than this.
const QUIET: Duration = Duration::from_secs(2);

/// How long after a key or another size the agent only draws the answer to it, which
/// is no work.
const ECHO: Duration = Duration::from_millis(500);

/// Whose turn it is, from the output of the agent and the input of the user.
#[derive(Debug, Clone)]
pub struct Turn {
    /// When the agent last did something on its own, or got a message.
    active_at: Option<SystemTime>,
    /// When the agent was last given a reason to draw without working.
    stirred_at: SystemTime,
}

impl Turn {
    /// The turn of the user, for an agent that begins to draw at `now`.
    #[must_use]
    pub fn new(now: SystemTime) -> Self {
        Self {
            active_at: None,
            stirred_at: now,
        }
    }

    /// Whether the agent works.
    #[must_use]
    pub fn works(&self, now: SystemTime) -> bool {
        is_within(self.active_at, QUIET, now)
    }

    /// Takes in that the user typed something or that the screen has another size.
    pub fn stirred(&mut self, now: SystemTime) {
        self.stirred_at = now;
    }

    /// Takes in that the user sent a message.
    pub fn told(&mut self, now: SystemTime) {
        self.stirred_at = now;
        self.active_at = Some(now);
    }

    /// Takes in that the agent printed something. Returns whether that is work.
    pub fn printed(&mut self, now: SystemTime) -> bool {
        let is_work = self.works(now) || !is_within(Some(self.stirred_at), ECHO, now);
        if is_work {
            self.active_at = Some(now);
        }
        is_work
    }
}

/// Whether `now` is less than `time` after `since`. A clock that was set back does not
/// make it longer.
#[must_use]
pub fn is_within(since: Option<SystemTime>, time: Duration, now: SystemTime) -> bool {
    since.is_some_and(|since| now.duration_since(since).is_ok_and(|ago| ago < time))
}

#[cfg(test)]
mod tests;
