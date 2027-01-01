use std::time::{Duration, SystemTime};

/// While an agent works, it moves its screen more often than this.
const QUIET: Duration = Duration::from_secs(2);

/// How long after a key or another size the agent only draws the answer to it, which
/// is no work.
const ECHO: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub struct Turn {
    /// When the agent last did something on its own, or got a message.
    active_at: Option<SystemTime>,
    /// When the agent was last given a reason to draw without working.
    stirred_at: SystemTime,
}

impl Turn {
    /// It is the turn of the user while the agent begins to draw.
    #[must_use]
    pub fn new(now: SystemTime) -> Self {
        Self {
            active_at: None,
            stirred_at: now,
        }
    }

    #[must_use]
    pub fn works(&self, now: SystemTime) -> bool {
        is_within(self.active_at, QUIET, now)
    }

    pub fn stirred(&mut self, now: SystemTime) {
        self.stirred_at = now;
    }

    pub fn told(&mut self, now: SystemTime) {
        self.stirred_at = now;
        self.active_at = Some(now);
    }

    /// Returns whether what the agent printed is work.
    pub fn printed(&mut self, now: SystemTime) -> bool {
        let is_work = self.works(now) || !is_within(Some(self.stirred_at), ECHO, now);
        if is_work {
            self.active_at = Some(now);
        }
        is_work
    }
}

/// A clock that was set back does not make the time longer.
#[must_use]
pub fn is_within(since: Option<SystemTime>, time: Duration, now: SystemTime) -> bool {
    since.is_some_and(|since| now.duration_since(since).is_ok_and(|ago| ago < time))
}

#[cfg(test)]
mod tests;
